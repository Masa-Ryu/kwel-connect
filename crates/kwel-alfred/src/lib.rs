use kwel_protocol::{Code, Item, LocalResponse, Profile};
use serde::Serialize;
use std::collections::BTreeMap;
/// Chrome activation is permitted only after the selected profile acknowledges
/// its opaque result reference. Failure produces the Workflow notification.
pub async fn open_acknowledged(
    response: impl std::future::Future<Output = kwel_protocol::Result<LocalResponse>>,
    activate: impl FnOnce() -> kwel_protocol::Result<()>,
) -> kwel_protocol::Result<()> {
    if !matches!(response.await?, LocalResponse::Open { ok: true, .. }) {
        return Err(kwel_protocol::Error(Code::OpenFailed));
    }
    activate()
}
pub const WAIT_VARIABLE: &str = "KWEL_CONNECTION_DEADLINE";
pub const WAIT_MILLIS: u64 = 45_000;
pub const PROFILE_DIAGNOSTIC_VARIABLE: &str = "KWEL_PROFILE_DIAGNOSTIC_LAST_ATTEMPT";
/// Set to "1" while the last diagnosis in this Alfred session found a mismatch.
pub const PROFILE_MISMATCH_VARIABLE: &str = "KWEL_PROFILE_MISMATCH";
pub const PROFILE_DIAGNOSTIC_INTERVAL_MILLIS: u64 = 5 * 60 * 1_000;
#[derive(Debug, Serialize)]
pub struct Output {
    pub skipknowledge: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rerun: Option<f32>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub variables: BTreeMap<String, String>,
    pub items: Vec<Row>,
}
#[derive(Debug, Serialize)]
pub struct Row {
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub arg: String,
    pub valid: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub variables: BTreeMap<String, String>,
}
pub fn notice(title: &str) -> Output {
    Output {
        skipknowledge: true,
        rerun: None,
        variables: BTreeMap::from([
            (WAIT_VARIABLE.into(), String::new()),
            (PROFILE_MISMATCH_VARIABLE.into(), String::new()),
        ]),
        items: vec![Row {
            title: title.into(),
            subtitle: String::new(),
            arg: String::new(),
            valid: false,
            variables: BTreeMap::new(),
        }],
    }
}
pub fn configuration_required() -> Output {
    let mut output = notice("Configure the Kwel Profile ID");
    output.items[0].subtitle =
        "Paste the Profile ID from Kwel Settings → Local Connection into Workflow Configuration."
            .into();
    output
}
pub fn can_diagnose_profile_mismatch(code: Code) -> bool {
    matches!(code, Code::Disconnected | Code::HostNotFound)
}
pub fn profile_diagnostic_due(previous_deadline: &str, previous_attempt: &str, now: u64) -> bool {
    previous_deadline
        .parse::<u64>()
        .ok()
        .is_some_and(|value| value > 0 && value <= now)
        && profile_diagnostic_interval_elapsed(previous_attempt, now)
}
pub fn profile_diagnostic_interval_elapsed(previous_attempt: &str, now: u64) -> bool {
    match previous_attempt
        .parse::<u64>()
        .ok()
        .filter(|value| *value > 0 && *value <= now)
    {
        Some(previous) => now.saturating_sub(previous) >= PROFILE_DIAGNOSTIC_INTERVAL_MILLIS,
        None => true,
    }
}
pub fn profile_mismatch(configured_profile: &str, profiles: &[Profile]) -> Option<Output> {
    if !kwel_protocol::id(configured_profile) {
        return None;
    }
    let configured_is_connected = profiles
        .iter()
        .any(|profile| profile.profile_id == configured_profile);
    let another_is_connected = profiles
        .iter()
        .any(|profile| profile.profile_id != configured_profile);
    if configured_is_connected || !another_is_connected {
        return None;
    }
    Some(profile_mismatch_notice())
}
pub fn profile_mismatch_notice() -> Output {
    let mut output = notice("Kwel Profile ID does not match");
    output.items[0].subtitle =
        "Copy the Profile ID again from Kwel Settings → Local Connection.".into();
    output
        .variables
        .insert(PROFILE_MISMATCH_VARIABLE.into(), "1".into());
    output
}
pub fn results(items: Vec<Item>, has_more: bool, profile: &str) -> Output {
    if items.is_empty() {
        if !has_more {
            return notice("No matching Kwel pages");
        }
        let mut output = notice("Search incomplete");
        output.items[0].subtitle = "Try again or refine your search.".into();
        return output;
    }
    let count = items.len();
    let mut output = notice("");
    output.items = items
        .into_iter()
        .map(|item| {
            let domain = if item.domain.trim().is_empty() {
                url::Url::parse(&item.url)
                    .ok()
                    .and_then(|url| url.host_str().map(String::from))
                    .unwrap_or_default()
            } else {
                item.domain
            };
            Row {
                title: item.title,
                subtitle: domain,
                arg: item.open_ref,
                valid: true,
                variables: BTreeMap::from([("KWEL_RESULT_PROFILE_ID".into(), profile.into())]),
            }
        })
        .collect();
    if has_more {
        output.items.push(Row {
            title: format!("Showing the first {count} results. Refine your search for more."),
            subtitle: String::new(),
            arg: String::new(),
            valid: false,
            variables: BTreeMap::new(),
        });
    }
    output
}
pub fn wait(code: Code, previous: &str, now: u64) -> Output {
    let maximum = now.saturating_add(WAIT_MILLIS);
    let deadline = previous
        .parse::<u64>()
        .ok()
        .filter(|value| *value > 0 && *value <= maximum)
        .unwrap_or(maximum);
    if now >= deadline {
        return notice(code.message());
    }
    let mut output = notice("Connecting to Kwel…");
    output.items[0].subtitle = "Keep Chrome open. Search results will appear automatically.".into();
    output.rerun = Some(1.0);
    output
        .variables
        .insert(WAIT_VARIABLE.into(), deadline.to_string());
    output
}
pub fn response(response: LocalResponse, profile: &str) -> Output {
    match response {
        LocalResponse::Search {
            items, has_more, ..
        } => results(items, has_more, profile),
        LocalResponse::Error { code, .. } => notice(code.message()),
        _ => notice(Code::SearchFailed.message()),
    }
}
