use bytes::Bytes;
use cc_switch_core::codex_state_db::{codex_state_db_paths, CODEX_STATE_DB_FILENAME};
use cc_switch_core::proxy::providers::{
    streaming::create_anthropic_sse_stream, transform::anthropic_to_openai_with_reasoning_content,
    transform_gemini::anthropic_to_gemini_with_shadow, transform_responses::anthropic_to_responses,
};
use futures::{stream, StreamExt};
use serde_json::{json, Value};

fn text_document() -> Value {
    json!({"type":"document", "title":"运行.log", "source":{
        "type":"text", "media_type":"text/plain", "data":"first\n第二行\n"
    }})
}

fn request() -> Value {
    json!({"model":"test-model", "max_tokens":100, "messages":[{
        "role":"user", "content":[{"type":"text","text":"Read this"}, text_document()]
    }]})
}

#[test]
fn chat_keeps_plain_text_attachment_title_and_complete_body() {
    let result = anthropic_to_openai_with_reasoning_content(request(), false).unwrap();
    assert_eq!(
        result["messages"][0]["content"][1]["text"],
        "运行.log\n\nfirst\n第二行\n"
    );
}

#[test]
fn responses_keeps_plain_text_attachments_in_messages_and_tool_output() {
    let result = anthropic_to_responses(request(), None, false, false).unwrap();
    assert_eq!(
        result["input"][0]["content"][1],
        json!({
            "type":"input_text", "text":"运行.log\n\nfirst\n第二行\n"
        })
    );
    let result = anthropic_to_responses(json!({"model":"test", "messages":[
        {"role":"assistant", "content":[{"type":"tool_use","id":"call_1","name":"read","input":{}}]},
        {"role":"user", "content":[{"type":"tool_result","tool_use_id":"call_1","content":[text_document()]}]}
    ]}), None, false, false).unwrap();
    let output = result["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "function_call_output")
        .unwrap();
    assert_eq!(output["output"][0]["text"], "运行.log\n\nfirst\n第二行\n");
}

#[test]
fn gemini_accepts_plain_text_attachment_without_base64_encoding() {
    let result = anthropic_to_gemini_with_shadow(request(), None, None, None).unwrap();
    assert_eq!(
        result["contents"][0]["parts"][1]["text"],
        "运行.log\n\nfirst\n第二行\n"
    );
}

#[tokio::test]
async fn empty_chat_finish_reason_does_not_close_text_or_hide_tool_stop() {
    let chunks = [
        json!({"choices":[{"delta":{"content":"checking"},"finish_reason":""}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"read","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}),
    ];
    let input = chunks
        .iter()
        .map(|chunk| format!("data: {chunk}\n\n"))
        .collect::<String>()
        + "data: [DONE]\n\n";
    let upstream = stream::iter([Ok::<_, std::io::Error>(Bytes::from(input))]);
    let output = create_anthropic_sse_stream(upstream)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .map(|chunk| String::from_utf8(chunk.unwrap().to_vec()).unwrap())
        .collect::<String>();
    let events: Vec<Value> = output
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter_map(|data| serde_json::from_str(data).ok())
        .collect();
    let endings: Vec<_> = events
        .iter()
        .filter(|event| event["type"] == "message_delta")
        .collect();
    assert_eq!(endings.len(), 1);
    assert_eq!(endings[0]["delta"]["stop_reason"], "tool_use");
    assert!(events
        .iter()
        .any(|event| event["content_block"]["name"] == "read"));
}

#[test]
fn codex_finds_sqlite_subdirectory_before_explicit_override() {
    let directory = tempfile::tempdir().unwrap();
    let explicit = directory.path().join("custom");
    let paths = codex_state_db_paths(
        directory.path(),
        &format!("sqlite_home = '{}'", explicit.display()),
    );
    assert_eq!(
        paths,
        vec![
            directory.path().join(CODEX_STATE_DB_FILENAME),
            directory
                .path()
                .join("sqlite")
                .join(CODEX_STATE_DB_FILENAME),
            explicit.join(CODEX_STATE_DB_FILENAME),
        ]
    );
    let paths = codex_state_db_paths(
        directory.path(),
        &format!(
            "sqlite_home = '{}'",
            directory.path().join("sqlite").display()
        ),
    );
    assert_eq!(paths.len(), 2);
}
