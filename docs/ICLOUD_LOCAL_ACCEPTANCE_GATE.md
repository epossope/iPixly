# iCloud controlled local acceptance

Local engineering checkpoint, 2026-12-26. No public release approval is implied by this document.

## Observed versus planned

- Real owner-operated direct login and primary cloud library count succeeded. An explicitly selected original's filename, byte size and capture-minute metadata matched. The signed original CDN URL was accepted after a narrowly scoped parser correction; the first media response was refused at range-header validation. A complete original with matching SHA-256 has **not** been published or proven.
- A consented schema-only observation found seven known cookie labels and all six selected session fields; sixteen unknown cookies were counted. No values, passwords, account identifiers, URLs or browser data were retained. Presence is not necessity, sufficiency or proof of restart persistence.
- Windows CurrentUser DPAPI envelope is tested on synthetic payloads; actual iCloud session preservation and revalidation remain unproven. The private provider interface is not an official Apple Photos API and can change.
- Existing paired native Wi-Fi import remains separate. Recent previously missing captures downloaded on the owner test device; ten-minute lightweight detection candidate is locally built, not yet installed as of this checkpoint.

## Product acceptance sequence

1. Owner chooses Connect iCloud in iPixly and the exact already registered device/archive, with an explicit preview of scope. No automatic archive binding or account reassignment. Sign-in/2FA is entered locally into a trusted user-owned authentication component; never expose credentials to webview IPC, arguments, environment, logs, browser-cookie extraction or diagnostics.
2. One provider-owned authenticated in-memory context for controlled tests, no repeated passwords during its lifetime. No background login retries, no password storage. Cancel/close revokes or retires the context; challenge/rejection asks owner to sign in only when needed.
3. Verify account/library/zone and explicit device/archive relationship before each scoped operation. Download a single owner-selected reference via HTTPS, no redirects, validate response status and complete byte range, exact length and independent SHA-256. Stage only; no archive or catalog writes during this proof.
4. Only with a demonstrated provider revalidation contract, minimal permitted session fields, exact scope and explicit owner opt-in, persist an encrypted current-user session. Test restart restore, expiry, revocation, wrong account/archive, tamper, disconnect and transient network behavior. Keep passwords/2FA codes out of persistence. Fall back to interactive owner sign-in on genuine expiry; no silent credential refresh.
5. After end-to-end one-original proof, test authoritative source IDs and role-aware de-duplication, Live still/motion, archive boundaries, cloud-only placeholders, paused/restarted transfer and non-destructive queue publication. No mass/automatic cloud sync until these pass. Do not mark unavailable originals complete, and do not infer collection/People/Memory parity.

Local builds may expose honest controlled diagnostic states only. Public packaging must not enable unverified provider features or hardcode the acceptance phone, account, counts, filenames, paths, or date. Preserve existing media and app behavior.
