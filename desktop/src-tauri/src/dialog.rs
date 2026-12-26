use serde::{Deserialize, Serialize};
use std::sync::{mpsc, Mutex};
use std::time::Duration;
use tauri::ipc::Channel;

pub(crate) type Dialog = Channel<Prompt>;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Choice {
    Confirm,
    InstallAndEnable,
    Alternative,
    Cancel,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Prompt {
    id: String,
    title: String,
    body: String,
    confirm_label: String,
    danger: bool,
    alternative: Option<String>,
    alternative_danger: bool,
    pub plugin: Option<PluginReview>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PluginReview {
    pub temporary: bool,
    pub local: bool,
    pub adapted: bool,
    pub icon: Option<String>,
    pub icon_color: Option<String>,
    pub icon_path: Option<String>,
    pub capabilities: Vec<String>,
    pub requested: Vec<String>,
    pub activation: Option<bool>,
    pub name: String,
    pub id: String,
    pub version: String,
    pub source: String,
    pub author: String,
    pub digest: String,
    pub unsigned: bool,
    pub access: Vec<String>,
}

struct Pending {
    id: String,
    reply: mpsc::Sender<Choice>,
    alternative: bool,
    activation: bool,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);

#[tauri::command]
pub(crate) fn answer_dialog(id: String, choice: Choice) -> Result<(), String> {
    let mut slot = PENDING.lock().map_err(|_| "确认请求不可用")?;
    let pending = slot
        .as_ref()
        .filter(|item| item.id == id)
        .ok_or("确认请求已失效")?;
    if (choice == Choice::Alternative && !pending.alternative)
        || (choice == Choice::InstallAndEnable && !pending.activation)
    {
        return Err("无效的确认选项".into());
    }
    let pending = slot.take().unwrap();
    pending
        .reply
        .send(choice)
        .map_err(|_| "确认请求已过期".into())
}

impl Prompt {
    pub fn new(title: &str, body: String, button: &str, danger: bool) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            title: title.into(),
            body,
            confirm_label: button.into(),
            danger,
            alternative: None,
            alternative_danger: false,
            plugin: None,
        }
    }

    pub fn alternative(mut self, label: &str, danger: bool) -> Self {
        self.alternative = Some(label.into());
        self.alternative_danger = danger;
        self
    }

    pub fn wait(self, channel: &Dialog) -> Result<Choice, String> {
        let (reply, receiver) = mpsc::channel();
        let id = self.id.clone();
        {
            let mut slot = PENDING.lock().map_err(|_| "确认请求不可用")?;
            if slot.is_some() {
                return Err("请先完成当前确认操作".into());
            }
            *slot = Some(Pending {
                id: id.clone(),
                reply,
                alternative: self.alternative.is_some(),
                activation: self
                    .plugin
                    .as_ref()
                    .is_some_and(|plugin| plugin.activation.is_some()),
            });
        }
        let result = channel
            .send(self)
            .map_err(|_| "无法显示确认框".to_string())
            .and_then(|_| {
                receiver
                    .recv_timeout(Duration::from_secs(300))
                    .map_err(|_| "确认超时，操作已取消".to_string())
            });
        let mut slot = PENDING.lock().map_err(|_| "确认请求不可用")?;
        if slot.as_ref().is_some_and(|item| item.id == id) {
            *slot = None;
        }
        result
    }

    pub async fn ask(self, channel: &Dialog) -> Result<Choice, String> {
        let channel = channel.clone();
        tauri::async_runtime::spawn_blocking(move || self.wait(&channel))
            .await
            .map_err(|_| "确认操作已中断")?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_bound_to_one_request_and_its_available_choices() {
        let prompt = Prompt::new("测试", String::new(), "确认", false);
        let id = prompt.id.clone();
        let channel = Dialog::new(move |_| {
            assert!(answer_dialog("stale".into(), Choice::Confirm).is_err());
            assert!(answer_dialog(id.clone(), Choice::Alternative).is_err());
            assert!(answer_dialog(id.clone(), Choice::InstallAndEnable).is_err());
            answer_dialog(id.clone(), Choice::Cancel).unwrap();
            assert!(answer_dialog(id.clone(), Choice::Confirm).is_err());
            Ok(())
        });
        assert_eq!(prompt.wait(&channel).unwrap(), Choice::Cancel);
        let prompt = Prompt::new("测试", String::new(), "确认", false).alternative("保留", false);
        let id = prompt.id.clone();
        let channel = Dialog::new(move |_| {
            answer_dialog(id.clone(), Choice::Alternative).unwrap();
            Ok(())
        });
        assert_eq!(prompt.wait(&channel).unwrap(), Choice::Alternative);
    }
}
