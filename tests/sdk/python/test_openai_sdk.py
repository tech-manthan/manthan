"""OpenAI Python SDK compatibility against a running Manthan Server (1.J).

Run by tests/sdk/run.py, which starts a scratch server with a real model and exports:
MANTHAN_SDK_BASE_URL (".../v1"), MANTHAN_SDK_API_KEY, MANTHAN_SDK_MODEL and, when an embedding
model is configured, MANTHAN_SDK_EMBED_MODEL. Without them every test is skipped.
"""

import base64
import json
import os
import unittest

try:
    import openai
except ImportError:  # pragma: no cover - reported by run.py
    openai = None

BASE_URL = os.environ.get("MANTHAN_SDK_BASE_URL")
API_KEY = os.environ.get("MANTHAN_SDK_API_KEY")
MODEL = os.environ.get("MANTHAN_SDK_MODEL")
EMBED_MODEL = os.environ.get("MANTHAN_SDK_EMBED_MODEL")

WEATHER_TOOL = {
    "type": "function",
    "function": {
        "name": "get_weather",
        "description": "Current weather for a city.",
        "parameters": {
            "type": "object",
            "properties": {"city": {"type": "string"}},
            "required": ["city"],
        },
    },
}


def skip_reason():
    if openai is None:
        return "the openai package is not installed (run `just sdk-setup`)"
    if not (BASE_URL and API_KEY and MODEL):
        return "no server: run through `just sdk-test` (MANTHAN_SDK_* not set)"
    return None


@unittest.skipIf(skip_reason() is not None, skip_reason() or "")
class OpenAiPythonSdk(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.client = openai.OpenAI(base_url=BASE_URL, api_key=API_KEY, max_retries=0, timeout=120)

    def test_models_list_and_retrieve(self):
        ids = [m.id for m in self.client.models.list()]
        self.assertIn(MODEL, ids)
        model = self.client.models.retrieve(MODEL)
        self.assertEqual(model.id, MODEL)
        self.assertEqual(model.object, "model")

    def test_chat_non_streaming(self):
        r = self.client.chat.completions.create(
            model=MODEL,
            messages=[
                {"role": "system", "content": "Answer in one word."},
                {"role": "user", "content": "What colour is the sky on a clear day?"},
            ],
            max_tokens=64,
            temperature=0,
        )
        self.assertEqual(r.object, "chat.completion")
        self.assertEqual(r.model, MODEL)
        self.assertTrue(r.id.startswith("chatcmpl-"), r.id)
        choice = r.choices[0]
        self.assertIn(choice.finish_reason, ("stop", "length"))
        self.assertTrue(choice.message.content, r)
        self.assertGreater(r.usage.prompt_tokens, 0)
        self.assertGreater(r.usage.completion_tokens, 0)
        self.assertEqual(r.usage.total_tokens, r.usage.prompt_tokens + r.usage.completion_tokens)

    def test_chat_streaming_with_usage(self):
        stream = self.client.chat.completions.create(
            model=MODEL,
            messages=[{"role": "user", "content": "Count from 1 to 5."}],
            max_tokens=48,
            stream=True,
            stream_options={"include_usage": True},
        )
        text, finish, usage, chunks = "", None, None, 0
        for chunk in stream:
            chunks += 1
            self.assertEqual(chunk.object, "chat.completion.chunk")
            if chunk.usage is not None:
                usage = chunk.usage
            for choice in chunk.choices:
                text += choice.delta.content or ""
                finish = choice.finish_reason or finish
        self.assertGreater(chunks, 2)
        self.assertTrue(text.strip(), "no streamed text")
        self.assertIn(finish, ("stop", "length"))
        self.assertIsNotNone(usage, "include_usage gives a final usage chunk")
        self.assertGreater(usage.completion_tokens, 0)

    def test_chat_streaming_with_the_raw_response(self):
        with self.client.chat.completions.with_streaming_response.create(
            model=MODEL,
            messages=[{"role": "user", "content": "Say hi."}],
            max_tokens=16,
            stream=True,
        ) as response:
            self.assertTrue(response.headers["content-type"].startswith("text/event-stream"))
            self.assertEqual(response.headers.get("x-manthan-model"), MODEL)
            self.assertIn("data: [DONE]", "".join(response.iter_text()))

    def test_tool_call(self):
        r = self.client.chat.completions.create(
            model=MODEL,
            messages=[{"role": "user", "content": "What is the weather in Paris? Use the tool."}],
            tools=[WEATHER_TOOL],
            tool_choice="required",
            max_tokens=128,
            temperature=0,
        )
        choice = r.choices[0]
        calls = choice.message.tool_calls
        self.assertTrue(calls, f"no tool call: {choice}")
        self.assertEqual(calls[0].type, "function")
        self.assertEqual(calls[0].function.name, "get_weather")
        self.assertTrue(calls[0].id)
        self.assertEqual(choice.finish_reason, "tool_calls")
        # The tiny model may produce malformed arguments; the field is always a string.
        self.assertIsInstance(calls[0].function.arguments, str)

        # Send the result back: a second turn with role "tool".
        follow = self.client.chat.completions.create(
            model=MODEL,
            messages=[
                {"role": "user", "content": "What is the weather in Paris? Use the tool."},
                choice.message.model_dump(exclude_none=True),
                {"role": "tool", "tool_call_id": calls[0].id, "content": json.dumps({"temp_c": 18})},
            ],
            tools=[WEATHER_TOOL],
            max_tokens=64,
        )
        self.assertIn(follow.choices[0].finish_reason, ("stop", "length", "tool_calls"))

    def test_tool_call_streaming(self):
        stream = self.client.chat.completions.create(
            model=MODEL,
            messages=[{"role": "user", "content": "Weather in Berlin? Use the tool."}],
            tools=[WEATHER_TOOL],
            tool_choice="required",
            max_tokens=128,
            stream=True,
        )
        name, finish = "", None
        for chunk in stream:
            for choice in chunk.choices:
                for call in choice.delta.tool_calls or []:
                    if call.function and call.function.name:
                        name += call.function.name
                finish = choice.finish_reason or finish
        self.assertEqual(name, "get_weather")
        self.assertEqual(finish, "tool_calls")

    def test_legacy_completions(self):
        r = self.client.completions.create(model=MODEL, prompt="The capital of France is", max_tokens=8)
        self.assertEqual(r.object, "text_completion")
        self.assertTrue(r.choices[0].text)

    @unittest.skipUnless(EMBED_MODEL, "no embedding model configured")
    def test_embeddings_float_and_base64(self):
        r = self.client.embeddings.create(model=EMBED_MODEL, input=["hello", "world"])
        self.assertEqual(len(r.data), 2)
        dims = len(r.data[0].embedding)
        self.assertGreater(dims, 8)
        self.assertEqual(r.model, EMBED_MODEL)
        raw = self.client.embeddings.with_raw_response.create(
            model=EMBED_MODEL, input="hello", encoding_format="base64"
        )
        body = json.loads(raw.text)
        packed = base64.b64decode(body["data"][0]["embedding"])
        self.assertEqual(len(packed), dims * 4)

    def test_errors_map_to_sdk_exceptions(self):
        with self.assertRaises(openai.NotFoundError) as caught:
            self.client.chat.completions.create(
                model="no-such-model", messages=[{"role": "user", "content": "x"}]
            )
        self.assertEqual(caught.exception.code, "model_not_found")
        bad = openai.OpenAI(base_url=BASE_URL, api_key="mk_live_wrong", max_retries=0)
        with self.assertRaises(openai.AuthenticationError):
            bad.models.list()
        with self.assertRaises(openai.BadRequestError):
            self.client.chat.completions.create(model=MODEL, messages=[], max_tokens=4)


if __name__ == "__main__":
    unittest.main(verbosity=2)
