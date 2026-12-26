//! Files attached to a message or a project, read through the Files API store for the model.

use base64::Engine as _;
use futures::StreamExt as _;
use manthan_db::FileRow;
use manthan_protocol::ids::FileId;
use serde_json::{Value, json};

use crate::AppState;

/// Text read of one attached file, at most.
const TEXT_BYTES: usize = 256 * 1024;
/// An attached image, at most.
const IMAGE_BYTES: usize = 8 * 1024 * 1024;

/// The stored part of an attachment.
pub(crate) fn part(row: &FileRow) -> Value {
    json!({
        "type": "file",
        "file_id": FileId::from_uuid(row.id).to_string(),
        "filename": row.filename,
        "media_type": row.media_type,
        "bytes": row.bytes,
    })
}

fn is_text(media_type: &str) -> bool {
    media_type.starts_with("text/")
        || matches!(
            media_type,
            "application/json" | "application/xml" | "application/yaml" | "application/x-yaml"
        )
}

async fn read(state: &AppState, row: &FileRow, max: usize) -> Option<Vec<u8>> {
    let mut stream = state.files.get(&row.storage_key).await.ok()?;
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;
        let room = max.saturating_sub(body.len());
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if body.len() >= max {
            break;
        }
    }
    Some(body)
}

/// What the model gets for one attachment: the text of a text file, an image when the model
/// sees images, or a line naming the file.
pub(crate) async fn for_model(state: &AppState, row: &FileRow, vision: bool) -> Value {
    let name = &row.filename;
    if is_text(&row.media_type)
        && let Some(body) = read(state, row, TEXT_BYTES).await
    {
        let text = String::from_utf8_lossy(&body);
        return json!({"type": "text", "text": format!("Attached file `{name}`:\n\n{text}")});
    }
    if vision
        && matches!(
            row.media_type.as_str(),
            "image/png" | "image/jpeg" | "image/webp" | "image/gif"
        )
        && usize::try_from(row.bytes).is_ok_and(|b| b <= IMAGE_BYTES)
        && let Some(body) = read(state, row, IMAGE_BYTES).await
    {
        let data = base64::engine::general_purpose::STANDARD.encode(&body);
        return json!({
            "type": "image_url",
            "image_url": {"url": format!("data:{};base64,{data}", row.media_type)}
        });
    }
    json!({"type": "text", "text": format!("[Attached file `{name}` ({}), not readable here]", row.media_type)})
}
