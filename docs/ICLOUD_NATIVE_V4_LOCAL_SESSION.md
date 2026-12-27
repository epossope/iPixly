# V4 local remembered-session runner (feature disabled)

The public native BatchAuthority.run_local_session uses typed
InstallationKeyStore, exact selected physical archive/active durable owner,
native InstallationKey/InstallationGrant and separate session epoch. No
renderer identity, raw cookie, password persistence or browser extraction.
Initial explicit connect calls native prompt only when no stored candidate
is used. Automatic missing/expired/invalid auth is typed SessionRequired or
SessionUnavailable, before prompt; RESTORE refusal never collects a new
password in the same operation. Exact local candidate is freshly DPAPI
inspected under stored current Grant before sending to the pinned native
provider. RESTORE Ready must still yield exact SOURCE and current owner.

After authenticated SOURCE, trusted native paired PhotoDB acquisition
callback receives same stable binding-key HMAC context and source account/
zone commitment. It returns TrustedCloudRoster from exact native bound
acquisition with snapshot revision/scope/epoch; adapter rechecks current
physical/linked scope and opaque principal. Known excluded GUIDs block;
ordinary exact mapped source with proven local absence may map. Explicit
ALL cloud consent also permits separate cloud provenance originals where
no known exact matched GUID exists: absent or nullable iPhone metadata is
not evidence of logical absence or a fake Apple logical match. Distinct
cloud source identity is retained, no guessed grouping. Known prior
ambiguous native history currently defers; exact identical legacy content
receipt (no merge/restore) is a separate required follow-up.

Provider checkpoint only fully settled authenticated page, persisted
under stable native scope in InstallationKeyStore; resumed MAC/boundary
verified by actual worker. Lightweight run does not overwrite full sweep
checkpoint. Current reviewed source rank order is ASCENDING with bounded
four-page windows; do not claim newest-only delta. Full continuation
covers remaining ranks. SAVE/renew only after settled terminal page, exact
current native grant + scope, native DPAPI inspect with fresh UTC and
claimed SHA/expiry, then atomic ciphertext persistence under authorization
recheck. Refused/re-auth revokes only current exact candidate plus
remembered-session epoch, never archive ownership or originals.

No real Apple auth/network/media or installation; real V4 pin remains
None. Source integration pending combined tests and separate zero-network
saved-session native Job fixture. No false claim of passwordless real
provider sync or complete iCloud import.
