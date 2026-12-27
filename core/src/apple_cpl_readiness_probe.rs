//! Optional CPL original-readiness metadata probe. The known source fields
//! suggest potential originals but never establish physical AFC readability.
//! No file path/name/ID/fingerprint/content leaves this in-memory diagnostic.
use super::apple_memory_probe::{exact_pk, integer, ordinary_columns};
use rusqlite::{Connection, Row};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};
const MAX_ROWS: usize = 500_000;
const MAX_CPL: usize = 100_000;
type Columns = BTreeMap<String, (String, i64)>;
#[derive(Clone, Eq, PartialEq)]
struct Fingerprint {
    kind: i64,
    bytes: Vec<u8>,
}
fn fingerprint_projection(c: &Columns, column: &str) -> String {
    if !c.contains_key(column) {
        return "0,NULL".into();
    }
    format!("CASE WHEN typeof({column})='text' THEN 1 WHEN typeof({column})='blob' THEN 2 ELSE 0 END,CASE WHEN typeof({column}) IN ('text','blob') AND length(CAST({column} AS BLOB)) BETWEEN 1 AND 128 THEN CAST({column} AS BLOB) ELSE NULL END")
}
fn fingerprint(r: &Row<'_>, i: usize) -> Option<Fingerprint> {
    let kind = r.get::<_, i64>(i).ok()?;
    if !matches!(kind, 1 | 2) {
        return None;
    }
    let bytes = r.get::<_, Option<Vec<u8>>>(i + 1).ok()??;
    if bytes.is_empty() || bytes.len() > 128 {
        return None;
    }
    Some(Fingerprint { kind, bytes })
}
fn model_entities(db: &Connection, deadline: Instant) -> Option<(BTreeSet<i64>, i64, i64)> {
    let c = ordinary_columns(db, "Z_PRIMARYKEY")?;
    if !integer(&c, "Z_ENT") || !c.contains_key("Z_NAME") {
        return None;
    }
    let mut q=db.prepare("SELECT Z_ENT,CASE WHEN Z_NAME IN ('Asset','GenericAsset') THEN 1 WHEN Z_NAME='AdditionalAssetAttributes' THEN 2 WHEN Z_NAME='InternalResource' THEN 3 ELSE 0 END FROM Z_PRIMARYKEY LIMIT 10001").ok()?;
    let mut rows = q.query([]).ok()?;
    let mut seen = BTreeSet::new();
    let mut assets = BTreeSet::new();
    let mut extra = None;
    let mut resource = None;
    while let Some(r) = rows.next().ok()? {
        if seen.len() >= 10_000 || Instant::now() >= deadline {
            return None;
        }
        let n: i64 = r.get(0).ok()?;
        if !(1..=99999).contains(&n) || !seen.insert(n) {
            return None;
        }
        match r.get::<_, i64>(1).ok()? {
            0 => {}
            1 => {
                assets.insert(n);
            }
            2 => {
                if extra.replace(n).is_some() {
                    return None;
                }
            }
            3 => {
                if resource.replace(n).is_some() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if assets.is_empty() {
        return None;
    }
    Some((assets, extra?, resource?))
}
fn positive(r: &Row<'_>, i: usize) -> Option<i64> {
    r.get::<_, Option<i64>>(i).ok().flatten().filter(|v| *v > 0)
}
#[derive(Default)]
struct State {
    extra_fk: Option<i64>,
    extra_rows: u64,
    extra_ambiguous: bool,
    original_size: Option<i64>,
    fp: Option<Fingerprint>,
    filename_present: bool,
    kind: Option<i64>,
    live: Option<bool>,
    #[cfg(feature = "experimental-cpl-read-plan")]
    planner_subtype: Option<i64>,
    main: u64,
    local: u64,
    remote: u64,
    local_fp: u64,
    local_resource_fp_present: u64,
    local_fp_kind_mismatch: u64,
    local_fp_value_mismatch: u64,
    #[cfg(feature = "experimental-cpl-read-plan")]
    local_resource: Option<i64>,
    #[cfg(feature = "experimental-cpl-read-plan")]
    local_file: Option<i64>,
    remote_fp: u64,
    main_size_mismatch: u64,
    main_size_unknown: u64,
    companion_local: u64,
    companion_remote: u64,
}
fn add(report: &mut BTreeMap<String, u64>, key: &str, n: u64) {
    *report.entry(format!("cpl_readiness.{key}")).or_default() += n
}
fn exact_integer_select(name: &str) -> String {
    format!("CASE WHEN typeof({name})='integer' THEN {name} ELSE NULL END")
}
pub(super) fn cpl_original_readiness(
    db: &Connection,
    table: &str,
) -> Option<BTreeMap<String, u64>> {
    inspect_cpl(db, table).map(|(counts, _)| counts)
}
fn inspect_cpl(
    db: &Connection,
    table: &str,
) -> Option<(BTreeMap<String, u64>, BTreeMap<i64, State>)> {
    let deadline = Instant::now() + Duration::from_secs(2);
    if !matches!(table, "ZASSET" | "ZGENERICASSET") {
        return None;
    }
    let ac = ordinary_columns(db, table)?;
    let xc = ordinary_columns(db, "ZADDITIONALASSETATTRIBUTES")?;
    let rc = ordinary_columns(db, "ZINTERNALRESOURCE")?;
    if !exact_pk(&ac)
        || !exact_pk(&xc)
        || !exact_pk(&rc)
        || ![
            "Z_ENT",
            "ZHIDDEN",
            "ZTRASHEDSTATE",
            "ZVISIBILITYSTATE",
            "ZADDITIONALATTRIBUTES",
            "ZKIND",
        ]
        .iter()
        .all(|n| integer(&ac, n))
        || !["ZDIRECTORY", "ZFILENAME"]
            .iter()
            .all(|n| ac.contains_key(*n))
        || !["Z_ENT", "ZASSET", "ZORIGINALFILESIZE"]
            .iter()
            .all(|n| integer(&xc, n))
        || ![
            "Z_ENT",
            "ZASSET",
            "ZRECIPEID",
            "ZVERSION",
            "ZDATASTORECLASSID",
            "ZDATASTORESUBTYPE",
            "ZRESOURCETYPE",
            "ZLOCALAVAILABILITY",
            "ZREMOTEAVAILABILITY",
            "ZFILEID",
            "ZDATALENGTH",
        ]
        .iter()
        .all(|n| integer(&rc, n))
    {
        return None;
    }
    let (asset_entities, extra_ent, resource_ent) = model_entities(db, deadline)?;
    let live_available = integer(&ac, "ZKINDSUBTYPE");
    let live_col = if live_available {
        exact_integer_select("ZKINDSUBTYPE")
    } else {
        "NULL".into()
    };
    let sql=format!("SELECT Z_PK,Z_ENT,CASE WHEN typeof(ZHIDDEN)='integer' AND ZHIDDEN=0 AND typeof(ZTRASHEDSTATE)='integer' AND ZTRASHEDSTATE=0 AND typeof(ZVISIBILITYSTATE)='integer' AND ZVISIBILITYSTATE=0 THEN 1 ELSE 0 END,CASE WHEN typeof(ZDIRECTORY)='text' AND (lower(ZDIRECTORY)='photodata/cplassets' OR lower(substr(ZDIRECTORY,1,20))='photodata/cplassets/') THEN 1 WHEN typeof(ZDIRECTORY)='text' AND lower(substr(ZDIRECTORY,1,5))='dcim/' THEN 2 ELSE 3 END,CASE WHEN typeof(ZFILENAME)='text' AND ZFILENAME!='' THEN 1 ELSE 0 END,{},{},{} FROM {} LIMIT {}",exact_integer_select("ZADDITIONALATTRIBUTES"),live_col,exact_integer_select("ZKIND"),table,MAX_ROWS+1);
    let mut q = db.prepare(&sql).ok()?;
    let mut rows = q.query([]).ok()?;
    let mut targets = BTreeMap::new();
    let mut total = 0;
    let mut other = 0;
    let mut dcim_without_name = 0;
    while let Some(r) = rows.next().ok()? {
        total += 1;
        if total > MAX_ROWS || Instant::now() >= deadline {
            return None;
        }
        if r.get::<_, i64>(2).ok()? != 1 {
            continue;
        }
        let class: i64 = r.get(3).ok()?;
        let filename_present = r.get::<_, i64>(4).ok()? == 1;
        if class == 3 {
            other += 1;
            continue;
        }
        if class == 2 {
            if !filename_present {
                dcim_without_name += 1
            }
            continue;
        }
        if class != 1 || targets.len() >= MAX_CPL {
            return None;
        }
        let pk: i64 = r.get(0).ok()?;
        if pk <= 0 || !asset_entities.contains(&r.get::<_, i64>(1).ok()?) {
            return None;
        }
        let state = State {
            extra_fk: positive(r, 5),
            filename_present,
            kind: r.get(7).ok()?,
            live: r.get::<_, Option<i64>>(6).ok()?.map(|n| n == 2),
            #[cfg(feature = "experimental-cpl-read-plan")]
            planner_subtype: r.get(6).ok()?,
            ..State::default()
        };
        if targets.insert(pk, state).is_some() {
            return None;
        }
    }
    drop(rows);
    drop(q);
    let sql = format!(
        "SELECT Z_PK,Z_ENT,{}, {},{} FROM ZADDITIONALASSETATTRIBUTES LIMIT {}",
        exact_integer_select("ZASSET"),
        exact_integer_select("ZORIGINALFILESIZE"),
        fingerprint_projection(&xc, "ZMASTERFINGERPRINT"),
        MAX_ROWS + 1
    );
    let mut q = db.prepare(&sql).ok()?;
    let mut rows = q.query([]).ok()?;
    let mut total = 0;
    while let Some(r) = rows.next().ok()? {
        total += 1;
        if total > MAX_ROWS || Instant::now() >= deadline {
            return None;
        }
        let Some(id) = positive(r, 2) else { continue };
        let Some(state) = targets.get_mut(&id) else {
            continue;
        };
        if r.get::<_, i64>(1).ok()? != extra_ent {
            return None;
        }
        state.extra_rows += 1;
        if state.extra_rows != 1 || positive(r, 0) != state.extra_fk || state.extra_fk.is_none() {
            state.extra_ambiguous = true;
            continue;
        }
        state.original_size = positive(r, 3);
        state.fp = fingerprint(r, 4);
    }
    drop(rows);
    drop(q);
    let names = [
        "ZASSET",
        "ZRECIPEID",
        "ZVERSION",
        "ZDATASTORECLASSID",
        "ZDATASTORESUBTYPE",
        "ZRESOURCETYPE",
        "ZLOCALAVAILABILITY",
        "ZREMOTEAVAILABILITY",
        "ZFILEID",
        "ZDATALENGTH",
    ];
    let values = names
        .iter()
        .map(|n| exact_integer_select(n))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT Z_PK,Z_ENT,{},{} FROM ZINTERNALRESOURCE LIMIT {}",
        values,
        fingerprint_projection(&rc, "ZFINGERPRINT"),
        MAX_ROWS + 1
    );
    let mut q = db.prepare(&sql).ok()?;
    let mut rows = q.query([]).ok()?;
    let mut total = 0;
    while let Some(r) = rows.next().ok()? {
        total += 1;
        if total > MAX_ROWS || Instant::now() >= deadline {
            return None;
        }
        let Some(id) = positive(r, 2) else { continue };
        let Some(state) = targets.get_mut(&id) else {
            continue;
        };
        if positive(r, 0).is_none() || r.get::<_, i64>(1).ok()? != resource_ent {
            return None;
        }
        let val = |i| r.get::<_, Option<i64>>(i).ok().flatten();
        // Conservative original-track evidence (historical forensic mapping,
        // not an iOS27 public guarantee). No preview/adjustment recipe is used.
        if val(3) != Some(0) || val(4) != Some(0) || val(5) != Some(0) {
            continue;
        }
        let file = positive(r, 10);
        let bytes = positive(r, 11);
        // A Live companion has its own byte length, not still's original size.
        // Separate raw counts; never infer complete Live assets from these.
        if val(7) == Some(3) && state.live == Some(true) && bytes.is_some() {
            if val(8) == Some(1) && file.is_some() {
                state.companion_local += 1
            }
            if val(8) == Some(-1) && val(9) == Some(1) {
                state.companion_remote += 1
            }
            continue;
        }
        if val(6) != Some(1)
            || !matches!(
                (state.kind, val(7)),
                (Some(0), Some(0 | 6)) | (Some(1), Some(1))
            )
        {
            continue;
        }
        state.main += 1;
        if state.extra_rows != 1
            || state.extra_ambiguous
            || state.original_size.is_none()
            || bytes.is_none()
        {
            state.main_size_unknown += 1;
            continue;
        }
        if bytes != state.original_size {
            state.main_size_mismatch += 1;
            continue;
        }
        let resource_fp = fingerprint(r, 12);
        let equal_fp = state
            .fp
            .as_ref()
            .is_some_and(|fp| resource_fp.as_ref() == Some(fp));
        if val(8) == Some(1) && file.is_some() {
            state.local += 1;
            #[cfg(feature = "experimental-cpl-read-plan")]
            {
                state.local_resource = positive(r, 0);
                state.local_file = file;
            }
            if equal_fp {
                state.local_fp += 1
            }
            if resource_fp.is_some() {
                state.local_resource_fp_present += 1;
            }
            if let (Some(source), Some(resource)) = (state.fp.as_ref(), resource_fp.as_ref()) {
                if source.kind != resource.kind {
                    state.local_fp_kind_mismatch += 1
                } else if source.bytes != resource.bytes {
                    state.local_fp_value_mismatch += 1
                }
            }
        }
        if val(8) == Some(-1) && val(9) == Some(1) {
            state.remote += 1;
            if equal_fp {
                state.remote_fp += 1
            }
        }
    }
    let mut report = BTreeMap::new();
    for k in [
        "visible_cpl_rows",
        "visible_other_non_dcim_non_cpl_rows",
        "visible_dcim_without_filename",
        "cpl_filename_present",
        "cpl_missing_or_ambiguous_extra",
        "cpl_missing_original_size",
        "cpl_no_main_original_track",
        "cpl_ambiguous_main_track",
        "cpl_main_size_mismatch_rows",
        "cpl_main_size_unknown_rows",
        "cpl_local_original_metadata_candidate",
        "cpl_local_original_metadata_candidate_equal_fp",
        "cpl_local_source_fp_usable",
        "cpl_local_resource_fp_usable",
        "cpl_local_both_fp_usable",
        "cpl_local_source_fp_missing_or_unusable",
        "cpl_local_resource_fp_missing_or_unusable",
        "cpl_local_fp_kind_mismatch",
        "cpl_local_fp_value_mismatch",
        "cpl_remote_only_metadata_candidate",
        "cpl_remote_only_metadata_candidate_equal_fp",
        "cpl_unknown",
        "cpl_live_source_rows",
        "cpl_live_unknown_subtype",
        "cpl_live_companion_local_track_rows",
        "cpl_live_companion_remote_track_rows",
    ] {
        add(&mut report, k, 0)
    }
    add(&mut report, "visible_cpl_rows", targets.len() as u64);
    add(&mut report, "visible_other_non_dcim_non_cpl_rows", other);
    add(
        &mut report,
        "visible_dcim_without_filename",
        dcim_without_name,
    );
    add(
        &mut report,
        "live_subtype_available",
        u64::from(live_available),
    );
    add(
        &mut report,
        "fingerprint_columns_available",
        u64::from(xc.contains_key("ZMASTERFINGERPRINT") && rc.contains_key("ZFINGERPRINT")),
    );
    for state in targets.values() {
        if Instant::now() >= deadline {
            return None;
        }
        add(
            &mut report,
            "cpl_filename_present",
            u64::from(state.filename_present),
        );
        add(
            &mut report,
            "cpl_missing_or_ambiguous_extra",
            u64::from(state.extra_rows != 1 || state.extra_ambiguous),
        );
        add(
            &mut report,
            "cpl_missing_original_size",
            u64::from(state.original_size.is_none()),
        );
        add(
            &mut report,
            "cpl_no_main_original_track",
            u64::from(state.main == 0),
        );
        add(
            &mut report,
            "cpl_ambiguous_main_track",
            u64::from(state.main > 1),
        );
        add(
            &mut report,
            "cpl_main_size_mismatch_rows",
            state.main_size_mismatch,
        );
        add(
            &mut report,
            "cpl_main_size_unknown_rows",
            state.main_size_unknown,
        );
        add(
            &mut report,
            "cpl_live_source_rows",
            u64::from(state.live == Some(true)),
        );
        add(
            &mut report,
            "cpl_live_unknown_subtype",
            u64::from(state.live.is_none()),
        );
        add(
            &mut report,
            "cpl_live_companion_local_track_rows",
            state.companion_local,
        );
        add(
            &mut report,
            "cpl_live_companion_remote_track_rows",
            state.companion_remote,
        );
        if state.main == 1 && state.local == 1 && state.filename_present {
            add(&mut report, "cpl_local_original_metadata_candidate", 1);
            add(
                &mut report,
                "cpl_local_original_metadata_candidate_equal_fp",
                state.local_fp,
            );
            let source = u64::from(state.fp.is_some());
            let resource = state.local_resource_fp_present;
            add(&mut report, "cpl_local_source_fp_usable", source);
            add(&mut report, "cpl_local_resource_fp_usable", resource);
            add(&mut report, "cpl_local_both_fp_usable", source * resource);
            add(
                &mut report,
                "cpl_local_source_fp_missing_or_unusable",
                1 - source,
            );
            add(
                &mut report,
                "cpl_local_resource_fp_missing_or_unusable",
                1 - resource,
            );
            add(
                &mut report,
                "cpl_local_fp_kind_mismatch",
                state.local_fp_kind_mismatch,
            );
            add(
                &mut report,
                "cpl_local_fp_value_mismatch",
                state.local_fp_value_mismatch,
            );
        } else if state.main == 1 && state.remote == 1 {
            add(&mut report, "cpl_remote_only_metadata_candidate", 1);
            add(
                &mut report,
                "cpl_remote_only_metadata_candidate_equal_fp",
                state.remote_fp,
            );
        } else {
            add(&mut report, "cpl_unknown", 1);
        }
    }
    Some((report, targets))
}
/// Exact V6 local-original role observations, only consumed by explicit plan.
#[cfg(feature = "experimental-cpl-read-plan")]
pub(super) struct ReadEvidence {
    pub row_id: i64,
    pub resource_id: i64,
    pub file_id: i64,
    pub size: u64,
    pub media_kind: i64,
    pub live: Option<bool>,
    pub equal_fingerprint: bool,
}
#[cfg(feature = "experimental-cpl-read-plan")]
pub(super) fn exact_local_read_evidence(db: &Connection, table: &str) -> Option<Vec<ReadEvidence>> {
    let (_, states) = inspect_cpl(db, table)?;
    Some(
        states
            .into_iter()
            .filter_map(|(row_id, s)| {
                if s.main != 1 || s.local != 1 || !s.filename_present {
                    return None;
                }
                Some(ReadEvidence {
                    row_id,
                    resource_id: s.local_resource?,
                    file_id: s.local_file?,
                    size: u64::try_from(s.original_size?).ok()?,
                    media_kind: s.kind?,
                    live: match (s.kind, s.planner_subtype) {
                        (Some(0), Some(2)) => Some(true),
                        (Some(0), Some(0 | 1 | 10)) | (Some(1), Some(100 | 101 | 102 | 103)) => {
                            Some(false)
                        }
                        _ => None,
                    },
                    equal_fingerprint: s.local_fp == 1,
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_metadata_candidates_never_count_thumbnails_stale_file_ids_or_other_sources() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE Z_PRIMARYKEY(Z_ENT INTEGER PRIMARY KEY,Z_NAME TEXT);INSERT INTO Z_PRIMARYKEY VALUES(3,'Asset'),(4,'AdditionalAssetAttributes'),(5,'InternalResource');
        CREATE TABLE ZASSET(Z_PK INTEGER PRIMARY KEY,Z_ENT INTEGER,ZDIRECTORY TEXT,ZFILENAME TEXT,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZVISIBILITYSTATE INTEGER,ZADDITIONALATTRIBUTES INTEGER,ZKINDSUBTYPE INTEGER,ZKIND INTEGER);
        INSERT INTO ZASSET VALUES(1,3,'PhotoData/CPLAssets/g1','PRIVATE.jpg',0,0,0,11,0,0),(2,3,'PhotoData/CPLAssets/g1','PRIVATE.jpg',0,0,0,12,2,0),(3,3,'PhotoData/CPLAssets/g1','PRIVATE.jpg',0,0,0,13,0,0),(4,3,'PhotoData/CPLAssets/g1','PRIVATE.jpg',0,0,0,14,0,0),(5,3,'PhotoData/CPLAssets/g1','PRIVATE.jpg',0,0,0,15,0,0),(6,3,'OTHER','PRIVATE.jpg',0,0,0,16,0,0),(7,3,'PhotoData/CPLAssets/g1','PRIVATE.jpg',1,0,0,17,0,0),(8,3,'DCIM/100APPLE',NULL,0,0,0,18,0,0),(9,3,'PhotoData/CPLAssets/g1','PRIVATE.jpg',0,0,0,19,0,0);
        CREATE TABLE ZADDITIONALASSETATTRIBUTES(Z_PK INTEGER PRIMARY KEY,Z_ENT INTEGER,ZASSET INTEGER,ZORIGINALFILESIZE INTEGER,ZMASTERFINGERPRINT TEXT);
        INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES(11,4,1,100,'PRIVATE1'),(12,4,2,200,'PRIVATE2'),(13,4,3,300,'PRIVATE3'),(14,4,4,400,'PRIVATE4'),(15,4,5,500,'PRIVATE5'),(19,4,9,900,'PRIVATE9'),(20,4,9,900,'PRIVATE9');
        CREATE TABLE ZINTERNALRESOURCE(Z_PK INTEGER PRIMARY KEY,Z_ENT INTEGER,ZASSET INTEGER,ZRECIPEID INTEGER,ZVERSION INTEGER,ZDATASTORECLASSID INTEGER,ZDATASTORESUBTYPE INTEGER,ZRESOURCETYPE INTEGER,ZLOCALAVAILABILITY INTEGER,ZREMOTEAVAILABILITY INTEGER,ZFILEID INTEGER,ZDATALENGTH INTEGER,ZFINGERPRINT TEXT);
        INSERT INTO ZINTERNALRESOURCE VALUES(21,5,1,0,0,0,1,0,1,1,1000,100,'PRIVATE1'),(22,5,2,0,0,0,1,0,-1,1,1100,200,'PRIVATE2'),(23,5,2,0,0,0,9,3,1,0,1200,350,NULL),(24,5,3,65741,0,0,1,0,1,1,1300,300,'PRIVATE3'),(25,5,4,0,0,0,1,0,1,1,1400,399,'PRIVATE4'),(26,5,5,0,0,0,1,0,1,1,1500,500,'PRIVATE5'),(27,5,5,0,0,0,1,0,-1,1,1500,500,'PRIVATE5'),(28,5,9,0,0,0,1,0,1,1,1900,900,'PRIVATE9');").unwrap();
        let r = cpl_original_readiness(&db, "ZASSET").unwrap();
        assert_eq!(r["cpl_readiness.visible_cpl_rows"], 6);
        assert_eq!(r["cpl_readiness.visible_other_non_dcim_non_cpl_rows"], 1);
        assert_eq!(r["cpl_readiness.visible_dcim_without_filename"], 1);
        assert_eq!(r["cpl_readiness.cpl_local_original_metadata_candidate"], 1);
        assert_eq!(r["cpl_readiness.cpl_remote_only_metadata_candidate"], 1);
        assert_eq!(
            r["cpl_readiness.cpl_local_original_metadata_candidate_equal_fp"],
            1
        );
        assert_eq!(r["cpl_readiness.cpl_unknown"], 4);
        assert_eq!(r["cpl_readiness.cpl_ambiguous_main_track"], 1);
        assert_eq!(r["cpl_readiness.cpl_no_main_original_track"], 1);
        assert_eq!(r["cpl_readiness.cpl_missing_or_ambiguous_extra"], 1);
        assert_eq!(r["cpl_readiness.cpl_main_size_mismatch_rows"], 1);
        assert_eq!(r["cpl_readiness.cpl_live_source_rows"], 1);
        assert_eq!(r["cpl_readiness.cpl_live_companion_local_track_rows"], 1);
        assert!(!format!("{r:?}").contains("PRIVATE"));
        db.execute_batch("UPDATE ZINTERNALRESOURCE SET ZFINGERPRINT='OTHER' WHERE Z_PK=21;")
            .unwrap();
        let r = cpl_original_readiness(&db, "ZASSET").unwrap();
        assert_eq!(
            r["cpl_readiness.cpl_local_original_metadata_candidate_equal_fp"],
            0
        );
        assert_eq!(r["cpl_readiness.cpl_local_both_fp_usable"], 1);
        assert_eq!(r["cpl_readiness.cpl_local_fp_value_mismatch"], 1);
        db.execute_batch("UPDATE ZINTERNALRESOURCE SET ZFINGERPRINT=NULL WHERE Z_PK=21;")
            .unwrap();
        let r = cpl_original_readiness(&db, "ZASSET").unwrap();
        assert_eq!(
            r["cpl_readiness.cpl_local_resource_fp_missing_or_unusable"],
            1
        );
        assert_eq!(r["cpl_readiness.cpl_local_source_fp_usable"], 1);
        db.execute_batch(
            "UPDATE ZINTERNALRESOURCE SET ZFINGERPRINT=X'5052495641544531' WHERE Z_PK=21;",
        )
        .unwrap();
        let r = cpl_original_readiness(&db, "ZASSET").unwrap();
        assert_eq!(r["cpl_readiness.cpl_local_fp_kind_mismatch"], 1);
        db.execute_batch("UPDATE ZINTERNALRESOURCE SET ZLOCALAVAILABILITY=0 WHERE Z_PK=21;")
            .unwrap();
        let r = cpl_original_readiness(&db, "ZASSET").unwrap();
        assert_eq!(r["cpl_readiness.cpl_local_original_metadata_candidate"], 0);
        assert_eq!(r["cpl_readiness.cpl_unknown"], 5);
        db.execute_batch("UPDATE ZINTERNALRESOURCE SET Z_ENT=99 WHERE Z_PK=21;")
            .unwrap();
        assert!(cpl_original_readiness(&db, "ZASSET").is_none());
        db.execute_batch("UPDATE ZINTERNALRESOURCE SET Z_ENT=5 WHERE Z_PK=21;")
            .unwrap();
        db.execute_batch("ALTER TABLE ZINTERNALRESOURCE RENAME TO OLD;CREATE VIEW ZINTERNALRESOURCE AS SELECT * FROM OLD;").unwrap();
        assert!(cpl_original_readiness(&db, "ZASSET").is_none());
    }
}
