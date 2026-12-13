pub use blockcell_channel_api::napcat::{
    retcode, ApiRequest, ApiResponse, FriendInfoData, GroupInfoData, LoginInfoData, SendMessageData,
};
use serde::{Deserialize, Serialize};

/// Stream chunk data for download_file_stream API.
/// The response returns file content in Base64-encoded chunks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamChunkData {
    /// Unique identifier for this stream session.
    pub stream_id: String,
    /// Base64-encoded chunk data.
    pub chunk_data: String,
    /// Current chunk index (0-based).
    pub chunk_index: i32,
    /// Total number of chunks.
    pub total_chunks: i32,
    /// Total file size in bytes.
    #[serde(default)]
    pub file_size: Option<i64>,
}

impl StreamChunkData {
    /// Decode the chunk data from Base64.
    pub fn decode_data(&self) -> Result<Vec<u8>, base64::DecodeError> {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        STANDARD.decode(&self.chunk_data)
    }
}

/// Event post type enumeration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostType {
    /// Message event.
    Message,
    /// Notice event.
    Notice,
    /// Request event.
    Request,
    /// Meta event.
    MetaEvent,
}

impl PostType {
    /// Parse from string.
    pub fn parse(s: &str) -> Self {
        match s {
            "message" => PostType::Message,
            "notice" => PostType::Notice,
            "request" => PostType::Request,
            "meta_event" => PostType::MetaEvent,
            _ => PostType::Message,
        }
    }
}

/// Message type enumeration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageType {
    /// Private message.
    Private,
    /// Group message.
    Group,
}

impl MessageType {
    /// Parse from string.
    pub fn parse(s: &str) -> Self {
        match s {
            "private" => MessageType::Private,
            "group" => MessageType::Group,
            _ => MessageType::Private,
        }
    }
}

/// Notice type enumeration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeType {
    /// Group file upload.
    GroupUpload,
    /// Group admin change.
    GroupAdmin,
    /// Group member decrease.
    GroupDecrease,
    /// Group member increase.
    GroupIncrease,
    /// Group ban.
    GroupBan,
    /// Friend add.
    FriendAdd,
    /// Group message recall.
    GroupRecall,
    /// Friend message recall.
    FriendRecall,
    /// Poke/notify.
    Notify,
    /// Other notice.
    Other,
}

impl NoticeType {
    /// Parse from string.
    pub fn parse(s: &str) -> Self {
        match s {
            "group_upload" => NoticeType::GroupUpload,
            "group_admin" => NoticeType::GroupAdmin,
            "group_decrease" => NoticeType::GroupDecrease,
            "group_increase" => NoticeType::GroupIncrease,
            "group_ban" => NoticeType::GroupBan,
            "friend_add" => NoticeType::FriendAdd,
            "group_recall" => NoticeType::GroupRecall,
            "friend_recall" => NoticeType::FriendRecall,
            "notify" => NoticeType::Notify,
            _ => NoticeType::Other,
        }
    }
}

/// Meta event type enumeration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaEventType {
    /// Lifecycle event.
    Lifecycle,
    /// Heartbeat event.
    Heartbeat,
}

impl MetaEventType {
    /// Parse from string.
    pub fn parse(s: &str) -> Self {
        match s {
            "lifecycle" => MetaEventType::Lifecycle,
            "heartbeat" => MetaEventType::Heartbeat,
            _ => MetaEventType::Lifecycle,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_api_request_send_private_msg() {
        let req =
            ApiRequest::send_private_msg("123456", &serde_json::json!("hello"), None, Some("req1"));
        assert_eq!(req.action, "send_private_msg");
        assert_eq!(req.echo, Some("req1".to_string()));
    }

    #[test]
    fn test_api_request_send_group_msg() {
        let req = ApiRequest::send_group_msg("654321", &serde_json::json!("world"), None, None);
        assert_eq!(req.action, "send_group_msg");
        assert!(req.echo.is_none());
    }

    #[test]
    fn test_api_response_is_success() {
        let resp = ApiResponse {
            status: "ok".to_string(),
            retcode: 0,
            data: serde_json::json!({"message_id": 123}),
            message: String::new(),
            wording: String::new(),
            echo: None,
        };
        assert!(resp.is_success());

        let fail_resp = ApiResponse {
            status: "failed".to_string(),
            retcode: 1400,
            data: serde_json::json!(null),
            message: "bad request".to_string(),
            wording: String::new(),
            echo: None,
        };
        assert!(!fail_resp.is_success());
    }

    #[test]
    fn test_api_response_error_message() {
        let resp = ApiResponse {
            status: "failed".to_string(),
            retcode: 1400,
            data: serde_json::json!(null),
            message: "bad request".to_string(),
            wording: "Invalid parameter".to_string(),
            echo: None,
        };
        assert_eq!(resp.error_message(), "Invalid parameter");

        let resp_no_wording = ApiResponse {
            status: "failed".to_string(),
            retcode: 1400,
            data: serde_json::json!(null),
            message: "bad request".to_string(),
            wording: String::new(),
            echo: None,
        };
        assert_eq!(resp_no_wording.error_message(), "bad request");
    }

    #[test]
    fn test_post_type_parse() {
        assert_eq!(PostType::parse("message"), PostType::Message);
        assert_eq!(PostType::parse("notice"), PostType::Notice);
        assert_eq!(PostType::parse("request"), PostType::Request);
        assert_eq!(PostType::parse("meta_event"), PostType::MetaEvent);
        assert_eq!(PostType::parse("unknown"), PostType::Message);
    }

    #[test]
    fn test_message_type_parse() {
        assert_eq!(MessageType::parse("private"), MessageType::Private);
        assert_eq!(MessageType::parse("group"), MessageType::Group);
        assert_eq!(MessageType::parse("unknown"), MessageType::Private);
    }
}
