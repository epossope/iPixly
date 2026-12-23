# iFoto - LocalSend v2.2 receiver (P1)

The real LocalSend Rust protocol core is derived from LocalSend v1.19.1,
commit e81861cbb444a423a86262b2731c917ba7ed2eaf, Apache-2.0. The narrow
vendored source copy in `third_party/localsend-core` adds explicit private IPv4
binding and same-private-subnet peer restriction; see its LICENSE and IFOTO-MODIFICATIONS.txt. No original vendor change,
Flutter UI, WebRTC, cloud or subnet scan. Use the root workspace lockfile.

The desktop `WifiPanel.svelte` invokes native Tauri commands in `localsend_ui.rs`.
A selected archive must have the existing importer owner; Wi-Fi writes use its
same archive lock and writer gate. No second writer is started. The user must explicitly click Connect and select the home private physical
Wi-Fi/Ethernet interface if ambiguous. A fresh six-digit PIN arms only the
current archive for ten minutes. A valid bounded offer with actual protocol
PIN authentication is automatically selected: no second desktop prompt, no
permanent trusted sender, no unconditional acceptance. Three wrong PIN guesses
per IP and thirty across the receiver lifetime block further guesses; a new
explicit Connect creates a new PIN. Reject missing/invalid PIN, unsupported
media, invalid paths, oversized batches, stopped/paused/busy archive or expired
window. Stop, archive/network change cancels reception. Ten-minute expiry only
closes admission/discovery; an already approved session drains with bounded
inactivity and chunk timeouts. Optional multicast sends only announce datagrams from this exact physical IPv4, destination 224.0.0.167:53317, TTL 1; no UDP receive/wildcard socket, group membership or subnet scan. A phone confirms via HTTPS /register. Manual address fallback remains available.
No auto-started listener, acceptance outside the explicit PIN window, web share, outbound transfer, or remote access.

Offline build/test: only a loopback UDP fixture socket, no LAN announcement or HTTPS receiver:

    cargo test --locked --offline -p ifoto-localsend -p ifoto-app
    cargo build --locked --offline -p ifoto-localsend
    cargo run --locked --offline -p ifoto-localsend -- --help

An independent receiver is available only when the desktop archive worker is
closed; the CLI takes the same exclusive archive lock. After explicit owner
consent and verifying private LAN/firewall scope, use a synthetic archive:

    ifoto-localsend.exe --receive "X:\selected-test-archive" --bind 192.168.1.20 [--announce]

Enter ENABLE-TRUSTED-LAN and approve each offer. Never
expose to public Wi-Fi/internet. Do not start CLI and desktop for same archive.

Each uploaded file ID is single-use. It stages exact advertised bytes, computes
local SHA-256 and checks sender SHA-256 if provided before publication. Missing
sender SHA is local hash only. Shared Store/Catalog/JobManager source=localsend;
identical bytes deduplicate/restore originals without overwrites. Completion
follows publication and catalog update. A bounded media/container signature check rejects obvious non-media before publication; this is not full decoding or malware validation. Ten-minute admission expiry does not interrupt an approved active batch. Stop/network loss or inactivity can interrupt; interrupted transfers must be re-offered with PIN; no byte-range resume. Session IDs are not persistent iOS asset IDs.

PROVEN (synthetic only): real upstream protocol-event processing, no-consent
refusal, offer approval/rejection, replay denial, streaming, size/hash checks,
deduplication, shared queue, exact wire announcement JSON, physical adapter filter, same-subnet guard, loopback-only source-bind socket fixture. The coding-agent tests have not started a physical LAN receiver. Physical acceptance of the current PIN-only auto-selection flow remains pending.
PENDING newly changed candidate: automatic PIN-only acceptance, refusal/stop, full iPhone transfer and original
export fidelity/metadata, Live Photo assembly, reverse sending. Physical device
and private-LAN acceptance tests are required before production claims.
