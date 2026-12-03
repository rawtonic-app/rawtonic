//! Linux QA-only transport experiment for Edit-all secondary regions.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::http::{Method, Request, Response};
use uuid::Uuid;

pub(crate) const SCHEME: &str = "rawtonic-eda-rgba";
const ORIGIN: &str = "tauri://localhost";
const MAX_FRAMES: usize = 8;
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(2);

type Frames = VecDeque<(Uuid, Instant, Vec<u8>)>;
static FRAMES: Mutex<Frames> = Mutex::new(VecDeque::new());

pub(crate) fn mode() -> Option<bool> {
    match std::env::var("RAWTONIC_QA_EDA_RGBA").as_deref() {
        Ok("timing") => Some(false),
        Ok("verify") => Some(true),
        _ => None,
    }
}

/// Add the raw-frame marker, its dimensions and a single-use UUID to the
/// existing region header. Refuse large frames so they use the PNG path.
pub(crate) fn publish(
    reply: &mut Vec<u8>,
    image: &image::RgbaImage,
    verify: bool,
) -> Result<bool, String> {
    if image.as_raw().len() > MAX_FRAME_BYTES {
        return Ok(false);
    }

    let image = crate::browser_colour::frame(image);
    let reference = verify
        .then(|| crate::preview_jpeg::encode_settled_like_as_is(&image, 1.0, Some(true)))
        .transpose()?;
    let width = image.width();
    let height = image.height();
    let mut body = image.into_owned().into_raw();
    // The normal RGB PNG discards source alpha.
    for rgba in body.as_chunks_mut::<4>().0 {
        rgba[3] = 255;
    }

    let id = Uuid::new_v4();
    let mut frames = FRAMES.lock().unwrap_or_else(|e| e.into_inner());
    frames.retain(|(_, at, _)| at.elapsed() < TTL);
    if frames.len() == MAX_FRAMES {
        frames.pop_front();
    }
    frames.push_back((id, Instant::now(), body));
    drop(frames);

    reply.extend_from_slice(b"RGBA");
    reply.extend_from_slice(&width.to_le_bytes());
    reply.extend_from_slice(&height.to_le_bytes());
    reply.extend_from_slice(id.as_bytes());
    reply.extend(reference.into_iter().flatten());
    Ok(true)
}

pub(crate) fn serve(label: &str, request: Request<Vec<u8>>, responder: tauri::UriSchemeResponder) {
    let body = (label == "main"
        && request.method() == Method::GET
        && request
            .headers()
            .get("origin")
            .is_some_and(|value| value == ORIGIN))
    .then(|| Uuid::parse_str(request.uri().path().trim_start_matches('/')).ok())
    .flatten()
    .and_then(|id| {
        let mut frames = FRAMES.lock().unwrap_or_else(|e| e.into_inner());
        frames.retain(|(_, at, _)| at.elapsed() < TTL);
        let index = frames.iter().position(|(key, _, _)| *key == id)?;
        frames.remove(index).map(|(_, _, body)| body)
    });
    responder.respond(
        Response::builder()
            .status(if body.is_some() { 200 } else { 404 })
            .header("Content-Type", "application/octet-stream")
            .header("Access-Control-Allow-Origin", ORIGIN)
            .header("Cache-Control", "no-store")
            .header("X-Content-Type-Options", "nosniff")
            .body(body.unwrap_or_default())
            .expect("static QA response headers"),
    );
}
