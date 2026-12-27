# Fresh Apple rows temporarily missing from AFC

Photos.sqlite and DCIM enumeration are separate read-only operations. An
unchanged coherent metadata revision at the end of a traversal does not
guarantee that the live directory listing has remained unchanged. An asset
may be recorded in metadata before its normal AFC listing is available.
Optimize Storage is another possible explanation; neither absence nor a
cloud association identifies which mechanism occurred on a particular iPhone.

After a fresh full traversal, the auto-importer now checks a bounded set of
exact visible primary paths that were never observed in that traversal:
recent capture timestamps (within a rolling 24 hours, modest clock skew allowed),
or new/different exact source identity/path compared to the previous
coherent in-memory snapshot of the same authenticated binding. Historical
verified, hidden, removed, unsafe, already observed/settled, recent-only,
or unbounded coverage is excluded. A recent-only or resumed pass can still perform a late re-list, but solely of exact primary paths explicitly checked by the priority phase and not returned, never of rows omitted by its cursor. At most 16 candidates per
round, at most two rounds, delays 5 and 15 seconds. For a larger cohort the second round rotates to the next group. The same rolling eligibility is reconstructed from a fresh coherent snapshot after restart, without persisting extra private paths. A recent priority group is checked before the broad priority list, using only exact path+UUID completed history to avoid unnecessary extra retries; normal SHA verification and full coverage are unchanged. Each round is capped by
a 15 second total re-list deadline and the ordinary exact path/list/stat
gate. Delay cooperates with pause, disable, archive change and manual
writer availability. The source revision and binding/generation are
revalidated before the retry; changing metadata requires normal fresh
reconciliation. The scheduler keeps the existing normal interval after
the bounded attempts. It never claims unavailable data copied.

When a file appears, it joins the existing normal SHA-verifying queue,
including the existing conservative Live companion logic; no alternate
read path or publication bypass. The older unresolved backlog outside this bounded set is not
repeated in these retries. This is mitigation for possible publication
timing, not proof that a particular missing file is cloud-only or locally
retrievable. Actual iPhone testing remains necessary.

Synthetic fixture: sqlite3 generated ZASSET with six invented rows,
timestamps relative to fixed Unix 1800000000, unique artificial UUIDs,
one already observed, two recently unpublished, old, hidden, future.
No phone, private metadata or original media was used.
