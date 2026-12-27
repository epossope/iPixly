# One-original full response compatibility (offline proof)

Pinned icloudpd 1.36.2 tests/test_partial_download.py (blob dae9c8bf7395bf51869732c3d35d4fba2ef9c7a5) describes HTTP 200 with Content-Range, and its mock sends that combination. Pinned src/icloudpd/download.py:85-92 independently interprets Content-Range regardless of status and :256-258 describes Apple's CDN returning it on every download. Prior single-original lab refused all 200 + Content-Range; the real aggregate media_range is consistent with that deterministic incompatibility, but we did not inspect the actual response and cannot assert which exact header arrived.

Accepted cases: HTTP 200 without Content-Range, HTTP 200 or 206 with exact complete numeric range covering bytes 0 through reference.size-1 and total reference.size. Content-Length must equal known expected size, coding identity, approved MIME, one sterile approved GET without redirect, and actual body must be exact size with independent owner SHA-256. Unknown total, nonzero start, partial/end mismatch, malformed/duplicate range, multipart and incomplete/oversize/hash mismatch are refused. No resume, automatic retry, second download or raw header persistence.

Finite phases: media_range_missing, media_range_syntax, media_range_start, media_range_total, media_range_end. No raw response contents or private information.

58 offline synthetic tests passed, including pinned library normal authentication mocked and complete 200 with full Content-Range in same one-original flow. No real network/account/owner media access, no activation, no live candidate/launcher; only known local Python + prepared dependencies copied for offline tests. The inherited runner flags remain false. Do not invoke owner runner.
