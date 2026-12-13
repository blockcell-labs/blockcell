use super::*;
use std::collections::BTreeSet;

#[test]
fn channel_directory_has_stable_unique_identities_and_available_subset() {
    let declared: Vec<_> = channel_plugin_catalog().collect();
    assert_eq!(
        declared
            .iter()
            .map(|plugin| plugin.channel)
            .collect::<Vec<_>>(),
        CHANNEL_NAMES
    );
    assert_eq!(
        declared
            .iter()
            .map(|plugin| plugin.id)
            .collect::<BTreeSet<_>>()
            .len(),
        declared.len()
    );
    for plugin in compiled_channel_plugins() {
        assert!(plugin.compiled);
        assert!(declared.contains(&plugin));
    }
    #[cfg(not(feature = "telegram"))]
    assert!(!compiled_channel_plugins().any(|plugin| plugin.channel == "telegram"));
    #[cfg(feature = "telegram")]
    assert!(compiled_channel_plugins().any(|plugin| plugin.channel == "telegram"));
}

#[test]
fn every_account_adapter_rejects_disabled_or_unknown_explicit_accounts() {
    for channel in CHANNEL_NAMES.iter().copied() {
        let mut value = serde_json::to_value(Config::default()).unwrap();
        value["channels"][channel]["accounts"] = serde_json::json!({"fixture": {"enabled": false}});
        let config: Config = serde_json::from_value(value).unwrap();
        for requested in ["fixture", "missing"] {
            let error = (find(channel).unwrap().resolve)(&config, Some(requested)).unwrap_err();
            assert!(
                error.to_string().contains(if requested == "fixture" {
                    "disabled"
                } else {
                    "Unknown account_id"
                }),
                "{channel}: {error}"
            );
        }
    }
}
