//! ProxyJump through the shared Docker `bastion` to `hidden` (reachable
//! only from bastion). Skipped unless TERMPEEK_TEST_BASTION_PORT is set.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use termpeek_core::*;

struct Hosts {
    env: Env,
    bastion: ConnectParams,
    hidden: ConnectParams,
}

fn hosts() -> Option<Hosts> {
    let env = Env::get()?;
    let Some(bport) = env.bastion_port else {
        eprintln!("skipping: TERMPEEK_TEST_BASTION_PORT not set");
        return None;
    };
    let auth = key_auth(&env)?;
    let mut bastion = ConnectParams::new("127.0.0.1", bport, env.user.clone(), auth.clone());
    bastion.connect_timeout = Duration::from_secs(10);
    let mut hidden = ConnectParams::new("hidden", 22, env.user.clone(), auth);
    hidden.connect_timeout = Duration::from_secs(10);
    Some(Hosts {
        env,
        bastion,
        hidden,
    })
}

/// Hands each hop its own recording prompter and remembers which hop
/// asked for what.
#[derive(Default)]
struct PerHop {
    made: Mutex<Vec<(String, usize, Arc<TestPrompter>)>>,
    passwords: Mutex<Vec<(String, String)>>,
}

impl PerHop {
    fn prompters(self: &Arc<Self>) -> impl Fn(&str, usize) -> Arc<dyn Prompter> + Send + Sync {
        let me = self.clone();
        move |label: &str, i: usize| {
            let mut p = TestPrompter::new();
            for (hop, pw) in me.passwords.lock().unwrap().iter() {
                if hop == label {
                    p = p.password(pw);
                }
            }
            let p = p.arc();
            me.made
                .lock()
                .unwrap()
                .push((label.to_string(), i, p.clone()));
            p as Arc<dyn Prompter>
        }
    }

    fn prompter(&self, i: usize) -> Arc<TestPrompter> {
        self.made
            .lock()
            .unwrap()
            .iter()
            .find(|(_, idx, _)| *idx == i)
            .map(|(_, _, p)| p.clone())
            .unwrap()
    }
}

async fn whoami(c: &Connection) -> String {
    let (out, _) = c.exec_capture("cat ~/whoami.txt", 64).await.unwrap();
    String::from_utf8_lossy(&out).trim().to_string()
}

async fn chain_retry(
    specs: Vec<HopSpec>,
    kh: KnownHosts,
    per: &Arc<PerHop>,
) -> Result<Chain, ChainError> {
    let f = per.prompters();
    let mut last = None;
    for attempt in 0..4u64 {
        match connect_chain(specs.clone(), kh.clone(), &f, no_creds()).await {
            Err(e) if e.code() == ErrorCode::Network => {
                last = Some(e);
                per.made.lock().unwrap().clear();
                tokio::time::sleep(Duration::from_millis(300 * (attempt + 1))).await;
            }
            r => return r,
        }
    }
    Err(last.unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn hidden_reached_through_bastion_with_trusted_keys() {
    let Some(h) = hosts() else { return };
    let dir = tempfile::tempdir().unwrap();
    let per = Arc::new(PerHop::default());
    let chain = chain_retry(
        vec![
            HopSpec::Connect(h.bastion.clone()),
            HopSpec::Connect(h.hidden.clone()),
        ],
        trusted_known_hosts(&h.env, dir.path()),
        &per,
    )
    .await
    .expect("chain");
    assert_eq!(chain.hops().len(), 2);
    assert_eq!(
        chain.labels(),
        vec![
            format!("127.0.0.1:{}", h.bastion.port),
            "hidden:22".to_string()
        ]
    );
    assert_eq!(whoami(chain.target()).await, "hidden");
    assert_eq!(whoami(&chain.hops()[0]).await, "bastion");
    // SFTP and shells work over the chain.
    let sftp = chain.target().sftp().await.unwrap();
    assert_eq!(sftp.canonicalize(".").await.unwrap(), "/home/tester");
    assert_eq!(chain.target().route().len(), 1);
    for i in 0..2 {
        let calls = per.prompter(i).calls.lock().unwrap().unknown.len();
        assert_eq!(calls, 0);
    }
    // Disconnecting the target closes the bastion hop the chain opened.
    assert!(chain.owns(0));
    chain.disconnect().await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(chain.target().is_closed());
    assert!(chain.hops()[0].is_closed());
}

#[tokio::test(flavor = "multi_thread")]
async fn each_hop_prompts_for_its_own_host_key_and_credentials() {
    let Some(h) = hosts() else { return };
    let Some(pw) = h.env.read("password") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let per = Arc::new(PerHop::default());
    per.passwords
        .lock()
        .unwrap()
        .push(("hidden:22".into(), pw.clone()));
    // Target uses password auth; bastion uses its key. Empty known_hosts.
    let mut hidden = h.hidden.clone();
    hidden.auth = AuthConfig::Password {
        credential_id: None,
    };
    let chain = chain_retry(
        vec![
            HopSpec::Connect(h.bastion.clone()),
            HopSpec::Connect(hidden),
        ],
        known_hosts(dir.path()),
        &per,
    )
    .await
    .expect("chain");
    assert_eq!(whoami(chain.target()).await, "hidden");

    let made: Vec<(String, usize)> = per
        .made
        .lock()
        .unwrap()
        .iter()
        .map(|(l, i, _)| (l.clone(), *i))
        .collect();
    assert_eq!(
        made,
        vec![
            (format!("127.0.0.1:{}", h.bastion.port), 0),
            ("hidden:22".to_string(), 1)
        ]
    );
    let b = per.prompter(0);
    let t = per.prompter(1);
    {
        let bc = b.calls.lock().unwrap();
        assert_eq!(bc.unknown.len(), 1);
        assert_eq!(bc.unknown[0].host, "127.0.0.1");
        assert_eq!(bc.unknown[0].port, h.bastion.port);
        // The target's password was never asked for (or sent) on the bastion hop.
        assert_eq!(bc.password, 0);
        let tc = t.calls.lock().unwrap();
        assert_eq!(tc.unknown.len(), 1);
        assert_eq!(tc.unknown[0].host, "hidden");
        assert_eq!(tc.unknown[0].port, 22);
        assert_eq!(tc.password, 1);
        assert_ne!(bc.unknown[0].fingerprint, tc.unknown[0].fingerprint);
    }
    // Both keys were remembered under their own names.
    let kh = known_hosts(dir.path());
    let info = chain.target().info();
    assert_eq!(info.host, "hidden");
    assert!(!kh.known_algorithms("hidden", 22).unwrap().is_empty());
    assert!(!kh
        .known_algorithms("127.0.0.1", h.bastion.port)
        .unwrap()
        .is_empty());
    chain.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_key_on_middle_hop_is_refused_before_target() {
    let Some(h) = hosts() else { return };
    let Some(target_key) = h.env.read("hostkeys/target/ssh_host_ed25519_key.pub") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    // Record the target's key as bastion's: bastion's real key is "changed".
    let kh = known_hosts(dir.path());
    let impostor = russh::keys::PublicKey::from_openssh(&target_key).unwrap();
    kh.add("127.0.0.1", h.bastion.port, &impostor).unwrap();
    let per = Arc::new(PerHop::default());
    let e = chain_retry(
        vec![
            HopSpec::Connect(h.bastion.clone()),
            HopSpec::Connect(h.hidden.clone()),
        ],
        kh.clone(),
        &per,
    )
    .await
    .unwrap_err();
    assert_eq!(e.index, 0);
    assert_eq!(e.code(), ErrorCode::HostKeyChanged, "{e}");
    assert_eq!(e.hop, format!("127.0.0.1:{}", h.bastion.port));
    // The target hop was never attempted.
    assert_eq!(per.made.lock().unwrap().len(), 1);
    assert_eq!(per.prompter(0).calls.lock().unwrap().changed.len(), 1);
    // Mapped into the crate error, the code is kept.
    let as_err: Error = e.into();
    assert_eq!(as_err.code(), ErrorCode::HostKeyChanged);

    // Wrong key for the target behind a good bastion: refused at hop 1.
    // A known_hosts with bastion's real key and the target's key for hidden.
    let dir2 = tempfile::tempdir().unwrap();
    let bad = dir2.path().join("bad_known_hosts");
    let bastion_line = std::fs::read_to_string(h.env.secrets.join("known_hosts"))
        .unwrap()
        .lines()
        .find(|l| l.starts_with(&format!("[127.0.0.1]:{} ", h.bastion.port)))
        .unwrap()
        .to_string();
    std::fs::write(&bad, format!("{bastion_line}\nhidden {target_key}\n")).unwrap();
    let kh3 = KnownHosts::new(vec![bad], dir2.path().join("app2").join("known_hosts"));
    let per = Arc::new(PerHop::default());
    let e = chain_retry(
        vec![
            HopSpec::Connect(h.bastion.clone()),
            HopSpec::Connect(h.hidden.clone()),
        ],
        kh3,
        &per,
    )
    .await
    .unwrap_err();
    assert_eq!(e.index, 1);
    assert_eq!(e.code(), ErrorCode::HostKeyChanged, "{e}");
    assert_eq!(e.hop, "hidden:22");
}

#[tokio::test(flavor = "multi_thread")]
async fn reused_jump_connection_stays_open_and_dropped_hop_is_named() {
    let Some(h) = hosts() else { return };
    let dir = tempfile::tempdir().unwrap();
    let kh = trusted_known_hosts(&h.env, dir.path());
    let bastion = Arc::new(
        connect_retry(h.bastion.clone(), kh.clone(), TestPrompter::new().arc())
            .await
            .unwrap(),
    );
    let per = Arc::new(PerHop::default());
    let chain = chain_retry(
        vec![
            HopSpec::Reuse(bastion.clone()),
            HopSpec::Connect(h.hidden.clone()),
        ],
        kh.clone(),
        &per,
    )
    .await
    .unwrap();
    assert!(!chain.owns(0));
    assert!(Arc::ptr_eq(&chain.hops()[0], &bastion));
    assert_eq!(whoami(chain.target()).await, "hidden");
    chain.disconnect().await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(chain.target().is_closed());
    assert!(!bastion.is_closed());
    assert_eq!(whoami(&bastion).await, "bastion");

    // A dropped middle hop is reported as that hop.
    let chain = chain_retry(
        vec![
            HopSpec::Connect(h.bastion.clone()),
            HopSpec::Connect(h.hidden.clone()),
        ],
        kh,
        &per,
    )
    .await
    .unwrap();
    let watcher = {
        let c = chain.clone();
        tokio::spawn(async move { c.closed().await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    chain.hops()[0].disconnect().await.unwrap();
    let d = tokio::time::timeout(Duration::from_secs(15), watcher)
        .await
        .expect("chain drop not detected")
        .unwrap();
    assert_eq!(d.index, 0);
    assert_eq!(d.hop, format!("127.0.0.1:{}", h.bastion.port));
    tokio::time::timeout(Duration::from_secs(15), chain.target().closed())
        .await
        .expect("target not closed after its hop dropped");
    bastion.disconnect().await.unwrap();
}
