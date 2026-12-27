"""Opt-in aggregate inspection of a CLOSED, local, coherent Apple Photos SQLite copy.

No device discovery, names/UUIDs/paths/coordinates, face records, predicate contents
or file bytes in the report. This is evidence for controlled test fixtures, not a
collection importer or an implementation of Apple Photos' UI ranking.
"""
import argparse
import json
import os
from pathlib import Path
import re
import sqlite3
import stat
import time

MAX_ROWS = 500_000
MAX_DB_BYTES = 1024 * 1024 * 1024
FIXED = {"ZASSET", "ZGENERICASSET", "ZPERSON", "ZDETECTEDFACE",
         "ZGENERICALBUM", "Z_PRIMARYKEY", "ZMOMENT", "ZMEMORY"}
RELATION = re.compile(r"Z_([1-9][0-9]{0,4})ASSETS\Z")
ASSET_FK = re.compile(r"Z_([1-9][0-9]{0,4})ASSETS\Z")


class Unsupported(Exception):
    pass


def quote(identifier):
    # Only constants or bounded numeric Core Data relationship identifiers.
    if not re.fullmatch(r"[A-Z0-9_]{1,60}", identifier):
        raise Unsupported()
    return '"' + identifier + '"'


def count(db, source):
    # The caller constructs source from fixed SQL and strictly validated
    # identifiers, never values selected from the stored library.
    return db.execute("SELECT count(*) " + source).fetchone()[0]


def shape(db, table):
    if table not in FIXED and not RELATION.fullmatch(table):
        raise Unsupported()
    # PRAGMA table_list distinguishes ordinary tables from views, virtual
    # tables and their shadow tables. No arbitrary schema SQL is evaluated.
    entries = db.execute(
        "SELECT type FROM pragma_table_list WHERE schema='main' AND name=?", (table,)
    ).fetchall()
    if entries != [("table",)]:
        return None
    cols = db.execute(f"PRAGMA main.table_info({quote(table)})").fetchall()
    return {row[1] for row in cols}


def bounded(db, table):
    n = db.execute(
        f"SELECT count(*) FROM (SELECT 1 FROM {quote(table)} LIMIT {MAX_ROWS + 1})"
    ).fetchone()[0]
    if n > MAX_ROWS:
        raise Unsupported()
    return n


def flags(db, table, column, values, where="1"):
    field = quote(column)
    base = f"FROM {quote(table)} WHERE ({where})"
    result = {"null": count(db, f"{base} AND {field} IS NULL")}
    for val in values:
        result[str(val)] = count(
            db, f"{base} AND typeof({field})='integer' AND {field}={val}"
        )
    result["other"] = count(db, base) - sum(result.values())
    return result


def types(db, table, column, where="1"):
    field = quote(column)
    base = f"FROM {quote(table)} WHERE ({where})"
    return {
        typ: count(db, f"{base} AND typeof({field})='{typ}'")
        for typ in ("null", "integer", "real", "text", "blob")
    }


def active_assets(alias="a"):
    return f"{alias}.ZHIDDEN=0 AND {alias}.ZTRASHEDSTATE=0 AND {alias}.ZVISIBILITYSTATE=0"


def people(db):
    person = shape(db, "ZPERSON")
    face = shape(db, "ZDETECTEDFACE")
    asset = shape(db, "ZASSET")
    if person is None or face is None:
        return {"status": "missing", "ui_visibility": "unproven"}
    if {"ZASSET", "ZPERSON"} <= face and not ({"ZASSETFORFACE", "ZPERSONFORFACE"} & face):
        pair = ("ZASSET", "ZPERSON")
        generation = "legacy"
    elif {"ZASSETFORFACE", "ZPERSONFORFACE"} <= face and not ({"ZASSET", "ZPERSON"} & face):
        pair = ("ZASSETFORFACE", "ZPERSONFORFACE")
        generation = "modern"
    else:
        pair = None
        generation = "ambiguous_or_unsupported"
    out = {"status": "shape_only", "face_relation": generation, "ui_visibility": "unproven",
           "person_rows": bounded(db, "ZPERSON"), "face_rows": bounded(db, "ZDETECTEDFACE"),
           "optional_fields": {
               k: k in person for k in (
                   "ZTYPE", "ZMANUALORDER", "ZSUGGESTEDFORCLIENTTYPE",
                   "ZQUESTIONTYPE", "ZKEYFACE", "ZVERIFIEDTYPE")
           }}
    for col in ("ZTYPE", "ZVERIFIEDTYPE"):
        if col in person:
            out[col] = flags(db, "ZPERSON", col, (0, 1))
    for col in ("ZMANUALORDER", "ZSUGGESTEDFORCLIENTTYPE", "ZQUESTIONTYPE"):
        if col in person:
            out[col] = types(db, "ZPERSON", col)
    if not pair or asset is None:
        return out
    if not {"Z_PK", "ZDISPLAYNAME", "ZFULLNAME", "ZVERIFIEDTYPE", "ZCLOUDDELETESTATE",
            "ZMERGETARGETPERSON", "ZKEYFACE"} <= person:
        return out
    if not {"Z_PK", "ZHIDDEN", "ZISINTRASH", "ZASSETVISIBLE"} <= face:
        return out
    if not {"Z_PK", "ZHIDDEN", "ZTRASHEDSTATE", "ZVISIBILITYSTATE"} <= asset:
        return out
    bounded(db, "ZASSET")
    # Same source relation used by the safe importer, solely as an aggregate
    # diagnostic. The count is not a count of native People cards or faces.
    afk, pfk = map(quote, pair)
    active = ("p.ZVERIFIEDTYPE IN (0,1) AND p.ZCLOUDDELETESTATE=0 "
              "AND (p.ZMERGETARGETPERSON IS NULL OR p.ZMERGETARGETPERSON=0)")
    named = ("((typeof(p.ZDISPLAYNAME)='text' AND length(trim(p.ZDISPLAYNAME))>0) OR "
             "(typeof(p.ZFULLNAME)='text' AND length(trim(p.ZFULLNAME))>0))")
    blank = ("(p.ZDISPLAYNAME IS NULL OR (typeof(p.ZDISPLAYNAME)='text' AND length(trim(p.ZDISPLAYNAME))=0)) "
             "AND (p.ZFULLNAME IS NULL OR (typeof(p.ZFULLNAME)='text' AND length(trim(p.ZFULLNAME))=0))")
    key = (f"EXISTS(SELECT 1 FROM ZDETECTEDFACE k JOIN ZASSET a ON a.Z_PK=k.{afk} "
           f"WHERE k.Z_PK=p.ZKEYFACE AND k.{pfk}=p.Z_PK "
           f"AND k.ZHIDDEN=0 AND k.ZISINTRASH=0 AND k.ZASSETVISIBLE=1 AND {active_assets()})")
    out["active_person_rows"] = count(db, f"FROM ZPERSON p WHERE {active}")
    out["active_named_rows"] = count(db, f"FROM ZPERSON p WHERE {active} AND {named}")
    out["active_blank_same_person_visible_key_rows"] = count(
        db, f"FROM ZPERSON p WHERE {active} AND {blank} AND {key}"
    )
    out["status"] = "source_shape_and_aggregate"
    return out


def relation_candidates(db, entity_names=("Album", "GenericAlbum")):
    ent_shape = shape(db, "Z_PRIMARYKEY")
    if not ent_shape or not {"Z_ENT", "Z_NAME"} <= ent_shape:
        return None
    entities = {}
    rows = db.execute("SELECT Z_ENT,Z_NAME FROM Z_PRIMARYKEY LIMIT 10001").fetchall()
    if len(rows) > 10000:
        raise Unsupported()
    for num, name in rows:
        if not isinstance(num, int) or not 0 < num <= 99999 or num in entities:
            raise Unsupported()
        entities[num] = name
    names = db.execute(
        "SELECT name FROM pragma_table_list WHERE schema='main' AND type='table' "
        "AND name GLOB 'Z_[0-9]*ASSETS' LIMIT 1001"
    ).fetchall()
    if len(names) > 1000:
        raise Unsupported()
    found = []
    for (table,) in names:
        m = RELATION.fullmatch(table)
        if not m or entities.get(int(m[1])) not in entity_names:
            continue
        cols = shape(db, table)
        acol = f"Z_{m[1]}ALBUMS"
        if not cols or acol not in cols:
            continue
        acols = [c for c in cols if (a := ASSET_FK.fullmatch(c)) and entities.get(int(a[1])) in ("Asset", "GenericAsset")]
        if len(acols) != 1:
            raise Unsupported()
        found.append((table, acol, acols[0], "Z_FOK_" + acols[0][2:] in cols))
    return found


def albums(db):
    cols = shape(db, "ZGENERICALBUM")
    if not cols:
        return {"status": "missing", "ui_order": "unproven"}
    out = {"status": "shape_only", "ui_order": "unproven",
           "optional_fields": {k: k in cols for k in
               ("ZPARENTFOLDER", "Z_FOK_PARENTFOLDER", "ZCUSTOMSORTKEY",
                "ZCUSTOMSORTASCENDING", "ZISPINNED", "ZCACHEDCOUNT", "ZCLOUDDELETESTATE")}}
    bounded(db, "ZGENERICALBUM")
    if not {"Z_PK", "ZKIND", "ZTRASHEDSTATE"} <= cols:
        return out
    active = "ZTRASHEDSTATE=0" + (" AND ZCLOUDDELETESTATE=0" if "ZCLOUDDELETESTATE" in cols else "")
    user = f"({active}) AND ZKIND=2"
    out["active_user_albums"] = count(db, f"FROM ZGENERICALBUM WHERE {user}")
    out["active_user_folders"] = count(db, f"FROM ZGENERICALBUM WHERE ({active}) AND ZKIND=4000")
    for col, vals in (("ZCUSTOMSORTKEY", (0, 1, 5)), ("ZCUSTOMSORTASCENDING", (0, 1)), ("ZISPINNED", (0, 1))):
        if col in cols:
            out[col] = flags(db, "ZGENERICALBUM", col, vals, user)
    if "Z_FOK_PARENTFOLDER" in cols:
        out["parent_rank_types"] = types(db, "ZGENERICALBUM", "Z_FOK_PARENTFOLDER", user)
    candidates = relation_candidates(db)
    out["membership_relation"] = "missing" if not candidates else "ambiguous" if len(candidates) != 1 else "unique"
    if candidates and len(candidates) == 1:
        table, album, asset, has_rank = candidates[0]
        bounded(db, table)
        aq, tq = quote(album), quote(table)
        # Raw link counts include only active user albums, but are not
        # guaranteed visible/transferable membership or deduplicated photos.
        scope = f"{aq} IN (SELECT Z_PK FROM ZGENERICALBUM WHERE {user})"
        out["active_user_album_link_rows"] = count(db, f"FROM {tq} WHERE {scope}")
        out["active_user_albums_without_link_rows"] = count(
            db, f"FROM ZGENERICALBUM WHERE {user} AND Z_PK NOT IN "
                f"(SELECT {aq} FROM {tq} WHERE {aq} IS NOT NULL)"
        )
        out["member_rank_present"] = has_rank
        if has_rank:
            rank = "Z_FOK_" + asset[2:]
            out["member_rank_types"] = types(db, table, rank, scope)
    out["status"] = "source_shape_and_aggregate"
    return out


def moments_and_memories(db):
    # A Moment is a direct source relationship; a Memory is not one.
    moment = shape(db, "ZMOMENT")
    memory = shape(db, "ZMEMORY")
    out = {"moment": {"status": "missing"}, "memory": {"membership": "unproven"}}
    if moment:
        bounded(db, "ZMOMENT")
        mo = {"status": "shape_only", "optional_fields": {
            k: k in moment for k in ("ZUUID", "ZTITLE", "ZTRASHEDSTATE",
                                      "ZSTARTDATE", "ZENDDATE", "ZREPRESENTATIVEDATE")
        }}
        assets = [(t, s) for t in ("ZASSET", "ZGENERICASSET") if (s := shape(db, t)) is not None]
        if len(assets) == 1:
            table, cols = assets[0]
            if {"Z_PK", "ZMOMENT", "ZHIDDEN", "ZTRASHEDSTATE", "ZVISIBILITYSTATE"} <= cols and {"Z_PK", "ZTRASHEDSTATE"} <= moment:
                bounded(db, table)
                mo["visible_asset_link_rows"] = count(
                    db, f"FROM {quote(table)} a JOIN ZMOMENT m ON a.ZMOMENT=m.Z_PK "
                        f"WHERE {active_assets()} AND m.ZTRASHEDSTATE=0"
                )
                mo["status"] = "source_shape_and_aggregate"
        out["moment"] = mo
    if memory:
        out["memory"]["optional_fields"] = {
            k: k in memory for k in ("ZUUID", "ZKEYASSET", "ZASSETLISTPREDICATE")
        }
        # Predicate data is never read, decoded or executed.
    return out


def inspect(db, seconds=8.0):
    db.execute("PRAGMA query_only=ON")
    db.execute("PRAGMA trusted_schema=OFF")
    deadline = time.monotonic() + seconds
    budget = 8000  # at most 8M virtual-machine opcodes
    def stop():
        nonlocal budget
        budget -= 1
        return int(budget <= 0 or time.monotonic() >= deadline)
    db.set_progress_handler(stop, 1000)
    result = {"contract": 1, "scope": "aggregate_only", "native_ui_parity": "unproven"}
    try:
        for name, fn in (("people", people), ("albums", albums), ("collections", moments_and_memories)):
            try:
                result[name] = fn(db)
            except (Unsupported, sqlite3.Error):
                # No SQLite error string, SQL, private table/row values or path.
                result[name] = {"status": "unavailable_or_budget_exceeded"}
    finally:
        db.set_progress_handler(None, 0)
    return result


def inspect_snapshot(path):
    p = Path(path)
    if not p.is_absolute():
        raise Unsupported()
    p = p.resolve(strict=True)
    before = p.stat()
    if not stat.S_ISREG(before.st_mode) or before.st_size > MAX_DB_BYTES:
        raise Unsupported()
    # Immutable is appropriate ONLY for a closed coherent scratch copy. Do
    # not silently ignore a pending WAL/journal or a shared-memory sidecar.
    def sidecars():
        return any(os.path.lexists(str(p) + suffix) for suffix in ("-wal", "-shm", "-journal"))
    if sidecars():
        raise Unsupported()
    db = sqlite3.connect(p.as_uri() + "?mode=ro&immutable=1", uri=True, timeout=0)
    try:
        result = inspect(db)
    finally:
        db.close()
    after = p.stat()
    if sidecars() or (before.st_size, before.st_mtime_ns, before.st_ino) != (after.st_size, after.st_mtime_ns, after.st_ino):
        raise Unsupported()
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--snapshot", required=True, help="absolute path of a CLOSED, authorized scratch copy")
    parser.add_argument("--confirm-closed-local-copy", action="store_true", required=True)
    args = parser.parse_args()
    try:
        print(json.dumps(inspect_snapshot(args.snapshot), sort_keys=True, indent=2))
    except (Unsupported, OSError, sqlite3.Error, ValueError):
        print('{"status":"unavailable_or_not_a_closed_copy"}')
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
