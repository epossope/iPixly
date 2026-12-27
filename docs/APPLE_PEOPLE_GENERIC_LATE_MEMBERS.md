# Generic Apple People identity and late imported members

No particular iPhone, record identifier, date, count or name is involved in
the runtime rule. Existing Apple adapter recognizes exact, visible,
same-person source face/member links. The graph verification feature remains
versioned and experimental; it is not proof of arbitrary future iOS layouts.
A materialized collection identity is the kind plus the hash of the actual
bound device identity plus the source Apple person UUID. Native auto-import's
registry separately holds device-to-archive authorization; no reassignment
was added. Manual shared-archive imports retain their existing behavior.
A separate archive/catalog keeps its own memberships and resources, even if
two fixture iPhones have equal source UUIDs and byte hashes.

A source group with no verified imported member cannot become a local
collection merely because its name/key crop occurs in the source. When an
exact visible member is imported later, its own authenticated Apple metadata
materializes the source group under that identity. When the selected key
original arrives later, only that exact member can become the key cover.
Missing originals remain missing; no synthetic local face or guessed member.

The coherent PhotoDB snapshot now carries source-key observations independent
of JPEG crop availability. A known changed valid same-person source key UUID
invalidates the old local key asset even when there is no new crop. A source
explicitly null/zero ZKEYFACE is accepted as no-key only with a recognized
integer key field and complete key schema in a recognized candidate group.
Missing/malformed/dangling/hidden/unsupported or no-current-candidate
observations are unknown, not proof of key removal, and preserve existing
verified key metadata. This keeps the previous exact crop cleanup behavior
separate from representative-key invalidation. Contradictory observation or
crop/key pairs are refused before any transaction. Observations only update
existing groups in the actual device scope and never create media or groups.
No files, album membership, favorites, hidden state or archive binding are
mutated by this reconciliation.

If a later supported iCloud import obtains original bytes, it must separately
prove account/library/zone mapping to the enrolled device and exact source
asset identity, role and catalog publication before contributing the
corresponding source-authored membership tag. The disabled cloud planner and
count trial do not establish that integration. No cloud or device access,
personal data or archive inspection was used for this change.
