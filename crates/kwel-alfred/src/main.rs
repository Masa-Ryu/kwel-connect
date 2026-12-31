use kwel_alfred::{Output, PROFILE_DIAGNOSTIC_VARIABLE, PROFILE_MISMATCH_VARIABLE, WAIT_VARIABLE};
use kwel_client::{Client, Operation};
#[cfg(target_os = "macos")]
use kwel_native_host::install::{self, Layout};
use kwel_native_host::paths::RuntimePaths;
use kwel_protocol::{Code, Error, LocalRequest, Result};
#[tokio::main(worker_threads = 2)]
async fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|value| value == "open") {
        if open(&args).await.is_err() {
            println!("Could not open this result. Search again.");
            std::process::exit(1);
        }
        return;
    }
    let output = search(&args).await;
    match serde_json::to_string(&output) {
        Ok(json) => println!("{json}"),
        Err(_) => std::process::exit(1),
    }
}
async fn search(args: &[String]) -> Output {
    let profile = args
        .windows(2)
        .find(|pair| pair[0] == "--profile-id")
        .map(|pair| pair[1].trim().to_lowercase())
        .unwrap_or_default();
    if !kwel_protocol::id(&profile) {
        return kwel_alfred::configuration_required();
    }
    let operation = match kwel_client::parse_args(args, "alfred") {
        Ok(Operation::Request(request @ LocalRequest::Search { .. })) => request,
        _ => return kwel_alfred::notice("Enter a search query of up to 200 characters."),
    };
    let paths = match RuntimePaths::current() {
        Ok(paths) => paths,
        Err(error) => return kwel_alfred::notice(error.0.message()),
    };
    #[cfg(target_os = "macos")]
    {
        let executable = match std::env::current_exe() {
            Ok(executable) => executable,
            Err(error) => {
                return kwel_alfred::notice(Error::from(error).0.message());
            }
        };
        let source = match executable.parent() {
            Some(source) => source,
            None => return kwel_alfred::notice(Code::UnsafePath.message()),
        };
        let layout = match Layout::current() {
            Ok(layout) => layout,
            Err(error) => return kwel_alfred::notice(error.0.message()),
        };
        if let Err(error) = install::install(source, &layout, &paths, true) {
            return kwel_alfred::notice(error.0.message());
        }
    }
    let client = Client { paths };
    match client.request(operation).await {
        Ok(response) => kwel_alfred::response(response, &profile),
        Err(Error(code)) if kwel_alfred::can_diagnose_profile_mismatch(code) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            wait_or_diagnose(
                &client,
                code,
                &profile,
                &std::env::var(WAIT_VARIABLE).unwrap_or_default(),
                &std::env::var(PROFILE_DIAGNOSTIC_VARIABLE).unwrap_or_default(),
                std::env::var(PROFILE_MISMATCH_VARIABLE).is_ok_and(|value| value == "1"),
                now,
            )
            .await
        }
        Err(error) => kwel_alfred::notice(error.0.message()),
    }
}
async fn wait_or_diagnose(
    client: &Client,
    code: Code,
    configured_profile: &str,
    previous_deadline: &str,
    previous_attempt: &str,
    previous_mismatch: bool,
    now: u64,
) -> Output {
    // A confirmed mismatch stays visible while the user types. Recheck it at the
    // usual interval without starting another connection wait.
    let attempt_diagnostic = if previous_mismatch {
        kwel_alfred::profile_diagnostic_interval_elapsed(previous_attempt, now)
    } else {
        kwel_alfred::profile_diagnostic_due(previous_deadline, previous_attempt, now)
    };
    let output = if previous_mismatch && !attempt_diagnostic {
        kwel_alfred::profile_mismatch_notice()
    } else if attempt_diagnostic {
        match tokio::time::timeout(std::time::Duration::from_secs(5), client.profiles()).await {
            Ok(Ok(profiles)) => kwel_alfred::profile_mismatch(configured_profile, &profiles)
                .unwrap_or_else(|| kwel_alfred::wait(code, previous_deadline, now)),
            _ => kwel_alfred::wait(code, previous_deadline, now),
        }
    } else {
        kwel_alfred::wait(code, previous_deadline, now)
    };
    let attempt = if attempt_diagnostic {
        now.to_string()
    } else {
        previous_attempt.to_owned()
    };
    if attempt.is_empty() {
        output
    } else {
        let mut output = output;
        output
            .variables
            .insert(PROFILE_DIAGNOSTIC_VARIABLE.into(), attempt);
        output
    }
}
async fn open(args: &[String]) -> Result<()> {
    let request = match kwel_client::parse_args(args, "alfred")? {
        Operation::Request(request @ LocalRequest::Open { .. }) => request,
        _ => return Err(Error(Code::InvalidRequest)),
    };
    kwel_alfred::open_acknowledged(Client::current()?.request(request), activate_chrome).await
}
fn activate_chrome() -> Result<()> {
    #[cfg(target_os = "macos")]
    if !std::process::Command::new("/usr/bin/open")
        .args(["-b", "com.google.Chrome"])
        .status()?
        .success()
    {
        return Err(Error(Code::OpenFailed));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kwel_alfred::PROFILE_DIAGNOSTIC_INTERVAL_MILLIS as INTERVAL;
    use kwel_native_host::server;
    use kwel_protocol::{EXTENSION_ID, Message};
    use tokio::sync::mpsc;

    const CONFIGURED: &str = "00000000-0000-4000-8000-00000000000a";
    const OTHER: &str = "00000000-0000-4000-8000-00000000000b";
    const NOW: u64 = 1_700_000_000_000;
    const MISMATCH: &str = "Kwel Profile ID does not match";

    async fn next(client: &Client, previous: &Output, now: u64) -> Output {
        let value = |name| previous.variables.get(name).map_or("", String::as_str);
        wait_or_diagnose(
            client,
            Code::Disconnected,
            CONFIGURED,
            value(WAIT_VARIABLE),
            value(PROFILE_DIAGNOSTIC_VARIABLE),
            value(PROFILE_MISMATCH_VARIABLE) == "1",
            now,
        )
        .await
    }

    #[tokio::test]
    async fn confirmed_mismatch_survives_typing_and_is_rechecked_at_the_interval() {
        #[cfg(target_os = "macos")]
        let parent = std::path::PathBuf::from("/private/tmp");
        #[cfg(target_os = "linux")]
        let parent = std::path::PathBuf::from("/tmp");
        #[cfg(windows)]
        let parent = std::env::temp_dir();
        let directory = tempfile::Builder::new()
            .prefix("kwal-")
            .tempdir_in(parent)
            .unwrap();
        let paths =
            RuntimePaths::at(directory.path().canonicalize().unwrap().join("runtime")).unwrap();
        let (input, receiver) = mpsc::channel(4);
        let (sender, mut output) = mpsc::channel(32);
        let copy = paths.clone();
        let host = tokio::spawn(async move {
            let origin = format!("chrome-extension://{EXTENSION_ID}/");
            server::run_transport(&origin, copy, receiver, sender).await
        });
        input
            .send(Ok(Message {
                profile_id: OTHER.into(),
                ..Message::new("hello")
            }))
            .await
            .unwrap();
        assert_eq!(output.recv().await.unwrap().kind, "hello-ack");
        // Every ping is one discovery probe of the connected profile.
        let pings = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = pings.clone();
        let peer = tokio::spawn(async move {
            while let Some(message) = output.recv().await {
                if message.kind == "ping" {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if input.send(Ok(Message::new("pong"))).await.is_err() {
                        break;
                    }
                }
            }
        });
        let probes = || pings.load(std::sync::atomic::Ordering::SeqCst);
        let client = Client { paths };

        let waiting = kwel_alfred::wait(Code::Disconnected, "", NOW);
        let expired = NOW + kwel_alfred::WAIT_MILLIS;
        let found = next(&client, &waiting, expired).await;
        assert_eq!(found.items[0].title, MISMATCH);
        assert_eq!(probes(), 1);

        let typed = next(&client, &found, expired + 1).await;
        let typed = next(&client, &typed, expired + INTERVAL - 1).await;
        assert_eq!(typed.items[0].title, MISMATCH);
        assert!(typed.rerun.is_none());
        assert_eq!(probes(), 1);
        let json = serde_json::to_string(&typed).unwrap();
        assert!(!json.contains(CONFIGURED) && !json.contains(OTHER));

        let rechecked = next(&client, &typed, expired + INTERVAL).await;
        assert_eq!(rechecked.items[0].title, MISMATCH);
        assert_eq!(probes(), 2);

        // Without another connected profile, the old diagnosis is not repeated.
        peer.abort();
        let _ = peer.await;
        let _ = host.await;
        let gone = next(&client, &rechecked, expired + INTERVAL * 2).await;
        assert_eq!(gone.items[0].title, "Connecting to Kwel…");
        assert_eq!(gone.variables[PROFILE_MISMATCH_VARIABLE], "");
    }
}
