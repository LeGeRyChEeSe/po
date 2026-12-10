//! `watch_video`: a video is watched in a context of its own, and only the answer comes back.
//!
//! A video takes a great deal of a conversation: on Strata, about 230 tokens per second of
//! 640x360 at 2 frames a second, up to some 16,000 for one video, and a chat resends it on every
//! turn. Here the model watches it in a separate call (the video and one question, no tools, no
//! history) and the conversation keeps only the text of the answer. Asking again with another
//! question costs little: the server keeps what it encoded of the video.

use po_core::{ContentBlock, Message, Role};
use po_core::ToolSpec;
use serde_json::json;

pub const TOOL: &str = "watch_video";

/// The instructions of the separate call: answer from what the video shows, with times.
pub const SYSTEM: &str = "You watch a video and answer one question about it for another assistant, who cannot see \
it. Answer from what the video shows, not from guesses: give times (\"at about 12 s\") for events, say what is \
uncertain, and say plainly when the video does not show what is asked. Be complete but brief: your answer is all \
the other assistant will know of the video.";

/// Declaration of the tool, offered when a model of the session can watch video.
pub fn spec() -> ToolSpec {
    ToolSpec::new(
        TOOL,
        "Watches a video file and answers a question about it, in a separate context: the video is not added to \
         this conversation (it would take thousands of tokens on every turn), only the answer is. Ask a precise \
         question; call it again with another question when you need another detail - the server keeps the \
         encoded video, so a second question is cheap; several points can go in one question. Use it for every \
         video: `read` and @ mentions do not attach videos here, and it sees the motion - never extract frames \
         or make a sheet of frames yourself (ffmpeg) to look at a video.",
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "The video file (mp4, webm, mov, mkv, avi)"},
                "question": {"type": "string", "description": "What to find out from the video, self-contained"}
            },
            "required": ["path", "question"]
        }),
    )
}

/// The one message of the separate call: the video, then the question.
pub fn message(media_type: &str, data: String, question: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![ContentBlock::Image { media_type: media_type.to_owned(), data }, ContentBlock::text(question.trim())],
    }
}

/// What the conversation keeps of a watch.
pub fn result_text(path: &str, answer: &str) -> String {
    format!("Answer from watching {path} in a separate context (the video itself is not in this conversation):\n\n{}", answer.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_carries_the_video_then_the_question() {
        let m = message("video/mp4", "QQ==".into(), " When does it turn red? ");
        assert!(matches!(&m.content[0], ContentBlock::Image { media_type, .. } if media_type == "video/mp4"));
        assert!(matches!(&m.content[1], ContentBlock::Text { text } if text == "When does it turn red?"));
    }

    #[test]
    fn the_spec_requires_a_path_and_a_question() {
        let spec = spec();
        assert_eq!(spec.name, TOOL);
        assert_eq!(spec.input_schema["required"], json!(["path", "question"]));
    }
}
