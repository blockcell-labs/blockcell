use blockcell_agent::{context::InteractionMode, runtime::desktop_chat_ui_hint};
use blockcell_core::{types::ChatMessage, Config, Paths};
use blockcell_memory::token::estimate_tokens;
use serde_json::json;
use std::time::Duration;

const CASES: &[(&str, &str)] = &[
    ("simple", "用一句话告诉我，什么是客单价？"),
    ("trend", "周一到周五的访客数是 12、18、15、23、20，帮我看看这几天的变化趋势。"),
    ("comparison", "基础版每月 20 元、空间 10 GB，专业版每月 40 元、空间 30 GB，都支持离线。帮我逐项对比这两种套餐。"),
    ("mix", "周一到周三订单数分别是 10、20、30 单，收入分别为 100、300、500 元。这三天线上 36 单、线下 24 单。帮我同时看看两项走势和渠道占比。"),
    ("follow", "只看当前选中的城市，换成柱状图。"),
];

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let protocol = desktop_chat_ui_hint("ws", Some(3), InteractionMode::Chat, "趋势", &json!(null)).unwrap();
    eprintln!("Desktop v3: {} cl100k tokens", estimate_tokens(&protocol));
    if std::env::args().nth(1).as_deref() != Some("--live") {
        return Ok(());
    }
    let config = Config::load(&Paths::new().config_file())?;
    let provider = blockcell_providers::create_main_provider(&config)?;
    for &(id, question) in CASES {
        let mut messages = vec![];
        let mut focus = json!(null);
        if id == "follow" {
            messages.push(ChatMessage::user("比较两城气温。"));
            messages.push(ChatMessage::assistant(concat!(
                "```blockcell-ui\n",
                r#"{"type":"chart","title":"温度","labels":["周一","周二"],"unit":"°C","series":[{"name":"北京","values":[10,12]},{"name":"杭州","values":[17,21]}]}"#,
                "\n```"
            )));
            focus = json!({"card":1,"series":2,"style":"area"});
        }
        let hint = desktop_chat_ui_hint("ws", Some(3), InteractionMode::Chat, question, &focus);
        let prompt = hint.map_or_else(|| question.to_owned(), |hint| format!("{question}\n\n{hint}"));
        messages.push(ChatMessage::user(&prompt));
        let result = tokio::time::timeout(Duration::from_secs(60), provider.chat(&messages, &[])).await;
        let response = match result {
            Ok(Ok(reply)) => reply.content.unwrap_or_default(),
            Ok(Err(_)) => anyhow::bail!("provider request failed for {id}"),
            Err(_) => anyhow::bail!("provider timed out for {id}"),
        };
        println!("{}", json!({"id":id,"response":response}));
    }
    Ok(())
}
