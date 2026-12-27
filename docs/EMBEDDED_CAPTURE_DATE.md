# Embedded capture timestamp evidence (V10 candidate)

The independent `core/src/embedded_date.rs` extracts metadata from an already
authorized, open read-only file. No path opening, filesystem timestamps, pixel
decode, EXIF DateTime (editing), Apple MakerNote heuristics, or container mvhd
clock. Source precedence remains Apple PhotoDB exact verified capture first.

* JPEG/TIFF/DNG: IFD0 Exif pointer -> unique DateTimeOriginal (0x9003), optional
  OffsetTimeOriginal (0x9011); valid Gregorian civil timestamp. An absent
  offset is unknown, NOT timezone zero. Malformed/duplicate tags fail closed.
* HEIF: only exact Exif item's structural cdsc relationship to primary pitm;
  iloc method 0 mdat or method 1 idat, bounded extents. No first-tile assumption.
  Unsupported relationships, malformed structures, unrelated thumbnails and
  unavailable metadata produce None (not an invented date).
* QuickTime: exact UTF-8 mdta key `com.apple.quicktime.creationdate` in
  moov/meta or moov/udta/meta, Apple plain container or ISO FullBox, requiring hdlr mdta; zoned ISO date only; ignores generic file or
  movie header creation dates. Conflicting metadata fails closed. Unsupported
  older metadata locations, formats, or zone-less movie values return None.

Contract: local_iso YYYY-MM-DDTHH:MM:SS, utc_offset_minutes Option<i32>,
source enum ExifOriginal or QuickTimeCreationDate. No UTC conversion implied.
The initial proposal was for a migration to add explicit embedded_original_local (civil ISO),
embedded_original_offset_minutes nullable, and embedded_original_source
(or a separate evidence table keyed by resource ID + verified SHA).
A normalized UTC timestamp is populated only when explicit numeric offset
can be applied; preserve original civil date/time because grouping in Photos
should use capture local day, not user's current PC timezone. Date provenance
must remain separate from Apple exact dates, from file_modified and from
legacy null. Do not clobber authoritative Apple data or user album flags, and
do not fabricate a date for missing originals/metadata.

Backfill should be explicit and bounded, page by stable resource ID, compare
ordinary held file identity, path, length and SHA proof as required by catalog,
commit results only for current exact unchanged resources, keep unknowns and
report counts. Do not blanket hash thousands on app launch, and no change to
originals. Coordinate schema and sorting/UI test before programming a writer.

Sources: CIPA DC-X010-2017 metadata mapping (DateTimeOriginal and its offset):
https://www.cipa.jp/std/documents/e/DC-X010-2017.pdf
Apple QuickTime metadata format:
https://developer.apple.com/documentation/quicktime-file-format/metadata_atoms_and_types
Apple metadata container and handler (plain QuickTime versus ISO FullBox):
https://developer.apple.com/documentation/quicktime-file-format/metadata_atom
https://developer.apple.com/documentation/quicktime-file-format/metadata_handler_atom
Apple explicit creation date identifier:
https://developer.apple.com/documentation/avfoundation/avmetadataidentifier/quicktimemetadatacreationdate
Apple movie atom creation clock is not equivalent to capture:
https://developer.apple.com/documentation/quicktime-file-format/movie_header_atom/creation_time
HEIF metadata API and relationship reference:
https://github.com/strukturag/libheif/blob/master/README.md

Synthetic proof: both TIFF byte orders; JPEG/DNG/TIFF 2015, offsetless 2019, leap
day 2016, invalid calendar/truncation, EXIF-only Original; HEIF metadata item
attached to the primary 2017 and not another item, method 0 and 1; MOV 2015-2019
with explicit positive/negative/Z offsets, plain and FullBox layouts, wrong handler rejection, duplicate key rejection and no
magic-string fallback; sparse 4 GB media payload is never read.

Standalone test (no Cargo dependency build):
rustc --edition=2021 --test core/src/embedded_date.rs -o embedded-date-tests.exe
.\embedded-date-tests.exe
7 PASS for the original parser lab. Actual source coverage is not yet proven; no media were
opened in this test or mutated.


## V10 integration candidate (local, review pending)
The additive table is now `embedded_capture_dates`: exact resource ID,
asset ID, catalog SHA-256, size, local civil ISO, nullable offset and source.
V9->V10 migration does not rewrite assets or originals. Library, search and
album queries join only exact current identities, suppress evidence for
AppleCapture and Live roles. Civil timestamps are used only as sorting/
grouping coordinates, not silently converted to UTC.

Apple USB/Wi-Fi shared finalization may collect evidence from the very
exclusive verified staged handle before publish, then bind it only after
successful checked publish/dedup and checked Live classification. Metadata
failure is non-fatal. No extra file hashing for this new-import metadata.

Recovery is an explicit user action under Settings → archive maintenance.
Each call processes at most 16 standalone fallback rows with a 128 MiB
upper byte budget and 5-second cooperative deadline; files beyond the hash
limit are counted skipped. Parse first; hash only real candidates. Held safe
ordinary source file+ancestors deny replacement while recording exact SHA
evidence. No background per-start scan, no bulk motion-companion hashing,
no writes to source files, no date override of Apple capture. Resume by
stable resource cursor while the UI remains mounted, stop after current page.
No promise all formats/large videos recovered; evidence is not a substitute
for originals in iCloud Optimize Storage. Standalone MOV creation dates must
have an exact mdta handler/key and no content.identifier Live marker.
