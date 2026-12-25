# manthan-client (Python)

Client library for Manthan Server: OpenAI-shaped chat, completions, embeddings and models, plus
API keys, account and usage, invites, flags, sign-in and the admin API. Python 3.10+, standard
library only, no telemetry.

```python
from manthan import Manthan

client = Manthan(base_url="https://your-server.example", api_key="mk_live_...")
reply = client.chat.completions.create(
    model="main-chat", messages=[{"role": "user", "content": "Hi"}]
)
print(reply.choices[0].message.content)
```

Guide: the "Client libraries" section of the Manthan documentation (`/docs/clients/python/` on
your server). Tests: `python3 -m unittest discover -s tests -p 'test_unit.py'`.
`src/manthan/types.py` and `src/manthan/_generated.py` are generated (`just clients-gen`).

Licence: FSL-1.1-ALv2 (`LICENSE.md`).
