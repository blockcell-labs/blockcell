use super::*;
use blockcell_storage::toggle_settings::JsonToggleSettings;
// ---------------------------------------------------------------------------
// Toggles: enable/disable skills and tools
// ---------------------------------------------------------------------------

pub(super) async fn handle_toggles_get(State(state): State<GatewayState>) -> impl IntoResponse {
    let settings = JsonToggleSettings::for_paths(&state.paths);
    match blockcell_core::blocking::spawn_blocking(move || settings.try_effective_store()).await {
        Ok(Ok(store)) => Json(store),
        Ok(Err(error)) => Json(serde_json::json!({"error": error.to_string()})),
        Err(error) => Json(serde_json::json!({"error": error.to_string()})),
    }
}

#[derive(Deserialize)]
pub(super) struct ToggleUpdateRequest {
    category: String, // "skills" or "tools"
    name: String,
    enabled: bool,
}

/// PUT /v1/toggles — update a single toggle
pub(super) async fn handle_toggles_update(
    State(state): State<GatewayState>,
    Json(req): Json<ToggleUpdateRequest>,
) -> impl IntoResponse {
    if req.category != "skills" && req.category != "tools" {
        return Json(serde_json::json!({ "error": "category must be 'skills' or 'tools'" }));
    }

    let settings = JsonToggleSettings::for_paths(&state.paths);
    match settings
        .set_enabled(&req.category, &req.name, req.enabled)
        .await
    {
        Ok(()) => Json(serde_json::json!({
            "status": "ok",
            "category": req.category,
            "name": req.name,
            "enabled": req.enabled,
        })),
        Err(error) => Json(serde_json::json!({"error": error.to_string()})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn toggle_updates_preserve_other_entries_and_reject_corruption() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("toggles.json");
        let settings = || JsonToggleSettings::new(path.clone());
        let original =
            serde_json::json!({"skills":{"alpha":false},"tools":{"shell":false},"extra":42});
        std::fs::write(&path, original.to_string())?;
        settings().set_enabled("tools", "beta", false).await?;
        assert_eq!(settings().try_effective_store()?["tools"]["beta"], false);
        settings().set_enabled("tools", "beta", true).await?;
        assert_eq!(settings().try_effective_store()?, original);
        std::fs::write(&path, "{broken")?;
        assert!(settings()
            .set_enabled("tools", "beta", false)
            .await
            .is_err());
        assert_eq!(std::fs::read_to_string(path)?, "{broken");
        Ok(())
    }
}
