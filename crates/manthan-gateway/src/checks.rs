//! Checks on chat requests that need flags or the model: content parts and images,
//! tools, schema limits, feature flags. `validate()` in `manthan-protocol` does the rest.

use std::collections::HashSet;

use base64::Engine as _;
use manthan_flags::{EvalContext, Flags, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::openai::{
    ChatCompletionRequest, ChatMessage, ContentPart, KnownContentPart, MessageContent,
    ResponseFormat, ToolChoice,
};
use serde_json::Value;

use crate::error::ApiError;

/// Image MIME types allowed in `data:` URLs.
const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

fn has(capabilities: &[String], what: &str) -> bool {
    capabilities.iter().any(|c| c == what)
}

fn disabled(flag: &str) -> ApiError {
    ApiError::new(ErrorCode::FeatureDisabled).param(flag)
}

/// Every flag- and model-dependent check on a chat request, before it is queued.
///
/// # Errors
/// The first failing check, with `param`.
pub fn chat(
    req: &ChatCompletionRequest,
    flags: &dyn Flags,
    who: &EvalContext,
    capabilities: &[String],
) -> Result<(), ApiError> {
    if req.messages.len() > flags.limits_max_messages(who) as usize {
        return Err(ApiError::new(ErrorCode::InvalidBody)
            .param("messages")
            .message("Too many messages."));
    }
    if req.logprobs == Some(true) && !flags.features_logprobs(who) {
        return Err(disabled("features.logprobs"));
    }
    let mut images = 0_u32;
    for (i, message) in req.messages.iter().enumerate() {
        let content = match message {
            ChatMessage::System(m) | ChatMessage::Developer(m) => Some(&m.content),
            ChatMessage::User(m) => Some(&m.content),
            ChatMessage::Assistant(m) => m.content.as_ref(),
            ChatMessage::Tool(m) => Some(&m.content),
        };
        let Some(MessageContent::Parts(parts)) = content else {
            continue;
        };
        for (j, part) in parts.iter().enumerate() {
            let at = format!("messages[{i}].content[{j}]");
            match part {
                ContentPart::Unsupported { .. } => {
                    return Err(ApiError::new(ErrorCode::UnsupportedContentPart)
                        .param(format!("{at}.type"))
                        .message("This content part type is not supported."));
                }
                ContentPart::Known(KnownContentPart::ImageUrl { image_url }) => {
                    images += 1;
                    let param = format!("{at}.image_url.url");
                    if !flags.features_vision(who) {
                        return Err(disabled("features.vision"));
                    }
                    if !has(capabilities, "vision") {
                        return Err(ApiError::new(ErrorCode::UnsupportedContentPart)
                            .param(param)
                            .message("This model does not take images."));
                    }
                    if images > flags.limits_max_images(who) {
                        return Err(ApiError::new(ErrorCode::InvalidBody)
                            .param(param)
                            .message("Too many images."));
                    }
                    if crate::images::is_remote(&image_url.url) {
                        // Fetched and checked after admission (`images::inline_remote`).
                        if !flags.features_vision_remote_urls(who) {
                            return Err(ApiError::new(ErrorCode::UnsupportedContentPart)
                                .param(param)
                                .message(
                                    "Images must be data: URLs; this server does not fetch \
                                     image URLs.",
                                ));
                        }
                        continue;
                    }
                    image(&image_url.url, flags.limits_max_image_bytes(who) as usize)
                        .map_err(|e| e.param(param))?;
                }
                ContentPart::Known(_) => {}
            }
        }
    }
    let mut schema_bytes = 0_usize;
    let max_bytes = flags.limits_max_schema_bytes(who) as usize;
    let max_depth = flags.limits_max_schema_depth(who) as usize;
    if let Some(ResponseFormat::JsonSchema { json_schema }) = &req.response_format {
        if !flags.features_json_schema(who) {
            return Err(disabled("features.json_schema"));
        }
        let param = "response_format.json_schema.schema";
        if let Some(schema) = &json_schema.schema {
            schema_bytes += schema_size(schema);
            check_schema(schema, schema_bytes, max_bytes, max_depth).map_err(|m| {
                ApiError::new(ErrorCode::InvalidResponseFormat)
                    .param(param)
                    .message(m)
            })?;
        }
    }
    tools(req, flags, who, &mut schema_bytes, max_bytes, max_depth)
}

fn tools(
    req: &ChatCompletionRequest,
    flags: &dyn Flags,
    who: &EvalContext,
    schema_bytes: &mut usize,
    max_bytes: usize,
    max_depth: usize,
) -> Result<(), ApiError> {
    let Some(tools) = req.tools.as_ref().filter(|t| !t.is_empty()) else {
        return Ok(());
    };
    if !flags.features_tools(who) {
        return Err(disabled("features.tools"));
    }
    let invalid = |param: String, message: &str| {
        ApiError::new(ErrorCode::InvalidTools)
            .param(param)
            .message(message.to_owned())
    };
    if tools.len() > flags.limits_max_tools(who) as usize {
        return Err(invalid("tools".to_owned(), "Too many tools."));
    }
    let mut names = HashSet::new();
    for (i, tool) in tools.iter().enumerate() {
        let Some(function) = tool
            .function
            .as_ref()
            .filter(|_| tool.tool_type == "function")
        else {
            return Err(invalid(
                format!("tools[{i}].type"),
                "Only function tools are supported.",
            ));
        };
        let name_ok = (1..=64).contains(&function.name.len())
            && function
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !name_ok {
            return Err(invalid(
                format!("tools[{i}].function.name"),
                "Invalid tool name.",
            ));
        }
        if !names.insert(function.name.as_str()) {
            return Err(invalid(
                format!("tools[{i}].function.name"),
                "Duplicate tool name.",
            ));
        }
        if let Some(parameters) = &function.parameters {
            let param = format!("tools[{i}].function.parameters");
            if !parameters.is_object() {
                return Err(invalid(param, "`parameters` must be a JSON Schema object."));
            }
            *schema_bytes += schema_size(parameters);
            check_schema(parameters, *schema_bytes, max_bytes, max_depth)
                .map_err(|m| invalid(param, m))?;
        }
    }
    if let Some(ToolChoice::Named(named)) = &req.tool_choice
        && !names.contains(named.function.name.as_str())
    {
        return Err(invalid(
            "tool_choice.function.name".to_owned(),
            "`tool_choice` names an unknown tool.",
        ));
    }
    Ok(())
}

fn schema_size(schema: &Value) -> usize {
    serde_json::to_vec(schema).map_or(usize::MAX, |v| v.len())
}

/// Size so far, depth, and local `$ref`s only (no remote fetches, T-SSRF-03).
fn check_schema(
    schema: &Value,
    total: usize,
    max_bytes: usize,
    max_depth: usize,
) -> Result<(), &'static str> {
    if total > max_bytes {
        return Err("The schemas are too large.");
    }
    let mut stack = vec![(schema, 1_usize)];
    while let Some((value, depth)) = stack.pop() {
        if depth > max_depth {
            return Err("The schema is nested too deeply.");
        }
        match value {
            Value::Object(map) => {
                if let Some(reference) = map.get("$ref")
                    && !reference.as_str().is_some_and(|r| r.starts_with('#'))
                {
                    return Err("`$ref` may only point inside the schema.");
                }
                stack.extend(map.values().map(|v| (v, depth + 1)));
            }
            Value::Array(items) => stack.extend(items.iter().map(|v| (v, depth + 1))),
            _ => {}
        }
    }
    Ok(())
}

/// A `data:` URL with an allowed image type and valid base64 of at most `max` bytes. http(s) URLs
/// are handled before this, by the flag `features.vision_remote_urls` and the checked fetch of
/// `images` (T-SSRF-01); every other scheme is refused here.
fn image(url: &str, max: usize) -> Result<(), ApiError> {
    let refuse = |message: &str| {
        ApiError::new(ErrorCode::UnsupportedContentPart).message(message.to_owned())
    };
    let Some(rest) = url.strip_prefix("data:") else {
        return Err(refuse("Images must be data: URLs."));
    };
    let Some((mime, data)) = rest.split_once(";base64,") else {
        return Err(refuse("Images must be base64 data: URLs."));
    };
    if !IMAGE_TYPES.contains(&mime.to_ascii_lowercase().as_str()) {
        return Err(refuse("Images must be PNG, JPEG, WebP or GIF."));
    }
    if data.len() / 4 * 3 > max + 3 {
        return Err(refuse("The image is too large."));
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| {
            ApiError::new(ErrorCode::InvalidBody).message("The image is not valid base64.")
        })?;
    if decoded.len() > max {
        return Err(refuse("The image is too large."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn schema_rules() {
        assert!(check_schema(&json!({"$ref": "#/defs/a"}), 10, 100, 5).is_ok());
        assert!(
            check_schema(
                &json!({"$ref": "http://169.254.169.254/latest"}),
                10,
                100,
                5
            )
            .is_err()
        );
        let mut deep = json!(1);
        for _ in 0..10 {
            deep = json!([deep]);
        }
        assert!(check_schema(&deep, 10, 100, 5).is_err());
        assert!(check_schema(&json!({}), 101, 100, 5).is_err());
    }

    #[test]
    fn image_rules() {
        assert!(image("data:image/png;base64,iVBORw0KGgo=", 100).is_ok());
        for bad in [
            "http://127.0.0.1/x.png",
            "file:///etc/passwd",
            "data:text/html;base64,PGI+",
            "data:image/png;base64,!!",
        ] {
            assert!(image(bad, 100).is_err(), "{bad}");
        }
        // L5: too large is `unsupported_content_part`, like every other refused image.
        let large = image("data:image/png;base64,iVBORw0KGgo=", 2).unwrap_err();
        assert_eq!(large.code, ErrorCode::UnsupportedContentPart);
    }
}
