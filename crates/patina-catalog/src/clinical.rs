//! Fetching the tables of patients and samples that studies publish
//! ([`patina_core::clinical_import::Published`]), and reading spreadsheets.
//!
//! Each table is read from its publisher when a person adds it to a project.
//! The few that can't be are read from copies in `catalog/clinical/copies/`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};

use patina_core::clinical::{self, Level, Origin, Reach, Table};
use patina_core::clinical_import::{
    self, Format, Plan, Published, Wish, parse, published_for, text_of,
};
use patina_core::metadata_csv::Csv;
use patina_core::project::Slide;
use patina_core::scans::is_scan;
use patina_core::setup::CASE_KEY;
use serde_json::{Map, Value, json};

use crate::Entry;
use crate::fetch::download_agent;

/// The largest table that is read, and the largest part of a spreadsheet.
const LIMIT: u64 = 256 * 1024 * 1024;
/// Patients asked about in one request.
const AT_ONCE: usize = 400;

/// Get a published table. `cases` are the project's patients it could have;
/// a service is asked about these alone, a file is read whole.
pub fn fetch(p: &Published, cases: &[String]) -> Result<Csv, String> {
    match p.format {
        Format::Parquet => parts(&p.urls(), |url| parquet(get(url)?)),
        Format::Csv if !p.copy.is_empty() => copied(&p.copy),
        Format::Csv => parse(&text_of(&get(&p.url)?)),
        Format::Xlsx => sheet(&get(&p.url)?, &p.sheet, p.header_row, p.first_row),
        Format::Gdc => gdc(&p.url, p.level, cases),
        Format::GeneralCommons => general_commons(&p.url, &p.study, cases),
    }
    .map_err(|e| format!("{}: {e}", p.name))
}

/// A table of `catalog/clinical/copies/`, unpacked.
fn copied(name: &str) -> Result<Csv, String> {
    let (_, gz) = crate::compiled::COPIES
        .iter()
        .find(|(n, _)| *n == name)
        .ok_or_else(|| format!("no copy {name}"))?;
    let mut text = String::new();
    flate2::read::GzDecoder::new(*gz)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    parse(&text)
}

/// Read a person's own file: a spreadsheet (its first sheet unless one is
/// named, with the columns named in the first row), or delimited text.
pub fn read(bytes: &[u8], sheet_name: &str) -> Result<Csv, String> {
    if bytes.starts_with(b"PK") {
        sheet(bytes, sheet_name, 1, 2)
    } else {
        parse(&text_of(bytes))
    }
}

// ---- importing, the same on this computer and on a server ----

fn told(plan: &Plan, reach: &Reach, slides: &[Slide]) -> Value {
    let mut out = serde_json::to_value(plan).unwrap_or_default();
    out["warnings"] = json!(plan.warnings(reach, slides));
    out
}

/// Plan the import of a table that someone has, and make it. What is told
/// holds the plan and its warnings; there is no table when it has no
/// patient of the project.
pub fn import(
    csv: &Csv,
    slides: &[Slide],
    old: &[Table],
    (id, name): (&str, &str),
    mut wish: Wish,
    mut origin: Origin,
) -> Result<(Value, Option<Table>), String> {
    // The same table again keeps what was said about it: the mapping a
    // person agreed to, for the columns it still has, and its source.
    if let Some(old) = old.iter().find(|t| t.id == id) {
        if wish.columns.is_none() {
            let there = clinical_import::plan(csv, slides, &wish)?.headers;
            let mut kept = old.columns.clone();
            kept.retain(|c| there.contains(&c.source));
            wish.columns = Some(kept);
        }
        for (new, old) in [
            (&mut origin.page, &old.origin.page),
            (&mut origin.licence, &old.origin.licence),
            (&mut origin.citation, &old.origin.citation),
        ] {
            if new.is_empty() {
                new.clone_from(old);
            }
        }
    }
    let plan = clinical_import::plan(csv, slides, &wish)?;
    let mut out = told(&plan, &wish.reach, slides);
    out["table"] = id.into();
    if !wish.reach.catalog.is_empty()
        && (origin.page.is_empty() || origin.licence.is_empty())
        && let Some(w) = out["warnings"].as_array_mut()
    {
        w.push("The table is about a published study, but its page or its licence is not given. Give both, so that others can check it.".into());
    }
    let table = (plan.matched > 0).then(|| plan.table(csv, id, name, wish.reach, origin));
    Ok((out, table))
}

/// Read the published tables about `slides` (those in `only`, or all) from
/// their publishers: what to tell about each, and those to store.
pub fn add_published(
    slides: &[Slide],
    only: &[String],
) -> Result<(Vec<Value>, Vec<Table>), String> {
    let all = published_for(slides);
    if let Some(x) = only.iter().find(|x| all.iter().all(|p| p.id != **x)) {
        return Err(format!(
            "no published table {x} is about slides of this project"
        ));
    }
    if all.is_empty() {
        return Err("Patina knows no published patient data for the slides of this project. Import a table instead".into());
    }
    let (mut out, mut new) = (Vec::new(), Vec::new());
    for p in all {
        if !only.is_empty() && !only.contains(&p.id) {
            continue;
        }
        let cases = p.cases(slides);
        let mut one = json!({
            "table": p.id, "name": p.name, "page": p.page, "licence": p.licence,
            "citation": p.citation, "notes": p.notes,
        });
        let got = if cases.is_empty() {
            Err("the study's slides name no case".to_owned())
        } else {
            fetch(p, &cases).and_then(|csv| p.read(csv, slides))
        };
        match got {
            Ok((plan, _)) if plan.matched == 0 => {
                one["error"] = "no patient of this project is in the table".into();
            }
            Ok((plan, t)) => {
                one["plan"] = told(&plan, &t.reach, slides);
                new.push(t);
            }
            Err(e) => one["error"] = e.into(),
        }
        out.push(one);
    }
    Ok((out, new))
}

// ---- what a project still lacks ----

/// What the tools that fill a gap are called, for the agent that is told.
pub struct Tools {
    pub add_published: &'static str,
    pub import: &'static str,
}

/// The studies of a project whose slides have no patient data, each with
/// what an agent could do about it. Slides that came from no catalog
/// dataset are one entry, without a `study`.
pub fn missing(slides: &[Slide], tables: &[Table], entries: &[Entry], tools: &Tools) -> Vec<Value> {
    let mut studies: BTreeMap<Option<&str>, Vec<&Slide>> = BTreeMap::new();
    for s in slides {
        studies.entry(clinical::catalog_of(s)).or_default().push(s);
    }
    let known = published_for(slides);
    let mut out = Vec::new();
    for (study, slides) in studies {
        let cases: BTreeSet<&str> = slides
            .iter()
            .filter_map(|s| s.value(CASE_KEY))
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .collect();
        let ids: BTreeSet<String> = cases.iter().map(|c| clinical::same(c)).collect();
        let has = |t: &Table| {
            slides.iter().any(|s| t.reach.covers(s))
                && t.rows
                    .iter()
                    .any(|r| ids.contains(&clinical::same(&r.patient)))
        };
        if tables.iter().any(has) {
            continue;
        }
        let scans = slides.iter().filter(|s| is_scan(s)).count();
        let mut one = json!({
            "slides": slides.len() - scans,
            "scans": scans,
            "patients": cases.len(),
        });
        let published: Vec<&str> = known
            .iter()
            .filter(|p| study.is_some_and(|s| p.datasets.iter().any(|d| d == s)))
            .map(|p| p.id.as_str())
            .collect();
        let entry = study.and_then(|s| entries.iter().find(|e| e.id == s));
        if let Some(s) = study {
            one["study"] = s.into();
        }
        if let Some(e) = entry {
            one["title"] = e.title.clone().into();
            one["page"] = e.homepage.clone().into();
            one["citation"] = e.citation.clone().into();
        }
        let next = if cases.is_empty() {
            "These images name no case, so no patient can be matched to them. Set the key Case on them first.".to_owned()
        } else if !published.is_empty() {
            one["published"] = json!(published);
            format!(
                "Patina knows where this study's table is. Run {} with dry_run, tell the person what it would add and on what terms, then add it.",
                tools.add_published
            )
        } else if let Some(s) = study {
            one["example_cases"] = json!(cases.iter().take(3).collect::<Vec<_>>());
            format!(
                "Patina knows no table for this study, so offer the person to look for one: the study's page, its paper and supplementary tables, and the archives it names (cBioPortal, GEO, Zenodo, TCIA). It needs a row for each patient or sample, a licence that allows this use, and patient ids that are the cases here (see example_cases): never match on order or on a number alone. Run {} with dry_run, study [\"{s}\"], page, licence and citation, check the suggested columns against the study's own description of them, and show the person before you import. If there is no such table, say so; never fill in values from the text of a paper or from memory.",
                tools.import
            )
        } else {
            format!(
                "These images came from no public study. Ask the person if they have a table of these patients, and run {} with dry_run on it. Don't look for these patients anywhere else.",
                tools.import
            )
        };
        one["next"] = next.into();
        out.push(one);
    }
    out
}

fn body(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Vec<u8>, String> {
    r.map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(LIMIT)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

fn get(url: &str) -> Result<Vec<u8>, String> {
    body(download_agent().get(url).call())
}

// ---- Parquet files ----

/// One table from its files, which must have the same columns.
fn parts(urls: &[String], read: impl Fn(&str) -> Result<Csv, String>) -> Result<Csv, String> {
    let mut all: Option<Csv> = None;
    for url in urls {
        let one = read(url).map_err(|e| format!("{url}: {e}"))?;
        match &mut all {
            None => all = Some(one),
            Some(all) if all.headers == one.headers => all.rows.extend(one.rows),
            Some(_) => {
                return Err(format!(
                    "{url} has other columns than the files before it: the publisher changed it"
                ));
            }
        }
    }
    all.ok_or_else(|| "the table has no file".into())
}

/// Read a Parquet file of plain columns. An empty cell is empty text; a
/// column of lists or records is refused.
fn parquet(bytes: Vec<u8>) -> Result<Csv, String> {
    use parquet::file::reader::{FileReader, SerializedFileReader};
    use parquet::record::Field;

    let bad = |e: parquet::errors::ParquetError| format!("not a table Patina can read: {e}");
    let file = SerializedFileReader::new(bytes::Bytes::from(bytes)).map_err(bad)?;
    let schema = file.metadata().file_metadata().schema_descr();
    let columns = schema.root_schema().get_fields();
    let headers = columns.iter().map(|f| f.name().to_owned()).collect();
    let mut rows = Vec::new();
    for row in file.get_row_iter(None).map_err(bad)? {
        let row = row.map_err(bad)?;
        let cell = |(name, f): (&String, &Field)| match f {
            Field::Null => Ok(String::new()),
            Field::Str(s) => Ok(s.trim().to_owned()),
            Field::Bool(b) => Ok(b.to_string()),
            Field::Int(n) => Ok(n.to_string()),
            Field::Long(n) => Ok(n.to_string()),
            Field::Float(n) => Ok(n.to_string()),
            Field::Double(n) => Ok(n.to_string()),
            _ => Err(format!(
                "the values of {name} are of a kind Patina can't read"
            )),
        };
        rows.push(row.get_column_iter().map(cell).collect::<Result<_, _>>()?);
    }
    Ok(Csv { headers, rows })
}

// ---- the Genomic Data Commons ----

/// Its records of `cases`, one row each, or one for each of their samples.
fn gdc(url: &str, level: Level, cases: &[String]) -> Result<Csv, String> {
    let mut rows = Vec::new();
    for some in cases.chunks(AT_ONCE) {
        let (expand, fields) = match level {
            Level::Patient => (
                "demographic,diagnoses",
                "submitter_id,disease_type,primary_site,project.project_id,follow_ups.days_to_follow_up,follow_ups.progression_or_recurrence",
            ),
            Level::Sample => ("samples", "submitter_id"),
        };
        let ask = json!({
            "filters": {"op": "in", "content": {"field": "submitter_id", "value": some}},
            "expand": expand,
            "fields": fields,
            "size": some.len(),
            "format": "JSON",
        });
        let answer = body(
            download_agent()
                .post(url)
                .header("Content-Type", "application/json")
                .send(ask.to_string()),
        )?;
        let answer: Value =
            serde_json::from_slice(&answer).map_err(|e| format!("not the expected answer: {e}"))?;
        let hits = answer["data"]["hits"]
            .as_array()
            .ok_or("the answer has no list of cases")?;
        for case in hits {
            match level {
                Level::Patient => rows.push(patient(case)),
                Level::Sample => rows.extend(samples(case)),
            }
        }
    }
    Ok(columns(rows))
}

type Named = BTreeMap<String, String>;

/// The plain values of a record. The commons' own bookkeeping is left out:
/// its identifiers, and when it changed what.
fn flat(prefix: &str, of: &Value, out: &mut Named) {
    for (k, v) in of.as_object().unwrap_or(&Map::new()) {
        let own = k.ends_with("_id") || k.ends_with("_uuid") || k.ends_with("_datetime");
        let text = match v {
            Value::String(s) => s.trim().to_owned(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => if *b { "Yes" } else { "No" }.to_owned(),
            _ => continue,
        };
        if !own && k != "state" {
            out.insert(format!("{prefix}{k}"), text);
        }
    }
}

fn patient(case: &Value) -> Named {
    let mut out = Named::new();
    let id = case["submitter_id"].as_str().unwrap_or_default();
    out.insert("submitter_id".into(), id.to_owned());
    if let Some(p) = case["project"]["project_id"].as_str() {
        out.insert("project_id".into(), p.to_owned());
    }
    flat(
        "",
        &json!({"disease_type": case["disease_type"], "primary_site": case["primary_site"]}),
        &mut out,
    );
    flat("demographic.", &case["demographic"], &mut out);
    let none = Vec::new();
    let diagnoses = case["diagnoses"].as_array().unwrap_or(&none);
    // Later events are listed as diagnoses too, in no order.
    let primary = |d: &&Value| d["diagnosis_is_primary_disease"] == true;
    if let Some(d) = diagnoses.iter().find(primary) {
        flat("diagnoses.", d, &mut out);
    } else if let [d] = &diagnoses[..] {
        flat("diagnoses.", d, &mut out);
    }
    let visits = case["follow_ups"].as_array().unwrap_or(&none);
    let seen = visits
        .iter()
        .map(|v| &v["days_to_follow_up"])
        .chain(diagnoses.iter().map(|d| &d["days_to_last_follow_up"]))
        .filter_map(Value::as_i64)
        .max();
    if let Some(days) = seen {
        out.insert("last_contact_days".into(), days.to_string());
    }
    let says = |w: &str| {
        visits
            .iter()
            .filter_map(|v| v["progression_or_recurrence"].as_str())
            .any(|x| x.eq_ignore_ascii_case(w))
    };
    if let Some(any) = ["Yes", "No"].into_iter().find(|w| says(w)) {
        out.insert("any_progression_or_recurrence".into(), any.into());
    }
    out
}

fn samples(case: &Value) -> Vec<Named> {
    let mut out = Vec::new();
    for s in case["samples"].as_array().unwrap_or(&Vec::new()) {
        let mut row = Named::new();
        flat("", s, &mut row);
        for (name, of) in [("case", case), ("submitter_id", s)] {
            let id = of["submitter_id"].as_str().unwrap_or_default();
            row.insert(name.into(), id.to_owned());
        }
        out.push(row);
    }
    out
}

/// Rows with every column any of them has.
fn columns(rows: Vec<Named>) -> Csv {
    let mut headers: Vec<String> = rows.iter().flat_map(|r| r.keys().cloned()).collect();
    headers.sort();
    headers.dedup();
    let rows = rows
        .into_iter()
        .map(|mut r| {
            headers
                .iter()
                .map(|h| r.remove(h).unwrap_or_default())
                .collect()
        })
        .collect();
    Csv { headers, rows }
}

// ---- NCI's General Commons ----

/// What a patient and a diagnosis are asked for. Its days are left out: they
/// count from a different day at each centre, and it does not say which.
const PATIENT: &str = "participant_id sex race ethnicity";
const DIAGNOSIS: &str = "participant_id diagnosis_id age_at_diagnosis primary_diagnosis morphology tumor_grade tissue_or_organ_of_origin site_of_resection_or_biopsy progression_or_recurrence last_known_disease_status vital_status";
/// The most rows it gives in one answer that Patina asks for.
const PAGE: usize = 1000;

/// Its patients `cases` of `study`, one row for each diagnosis.
fn general_commons(url: &str, study: &str, cases: &[String]) -> Result<Csv, String> {
    let list = |what: &str, fields: &str, some: &[String]| -> Result<Vec<Value>, String> {
        let mut all = Vec::new();
        let mut failed = 0;
        loop {
            let ask = json!({
                "query": format!("query($study: String!, $of: [String], $from: Int) {{ {what}(phs_accession: $study, participant_ids: $of, first: {PAGE}, offset: $from) {{ {fields} }} }}"),
                "variables": {"study": study, "of": some, "from": all.len()},
            });
            let answer = body(
                download_agent()
                    .post(url)
                    .header("Content-Type", "application/json")
                    .send(ask.to_string()),
            )?;
            let answer: Value = serde_json::from_slice(&answer)
                .map_err(|e| format!("not the expected answer: {e}"))?;
            let Some(got) = answer["data"][what].as_array() else {
                // Its database drops out for a moment now and then.
                failed += 1;
                if failed < 3 {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    continue;
                }
                let why = answer["errors"][0]["message"].as_str();
                return Err(why.unwrap_or("the answer has no list").to_owned());
            };
            all.extend(got.iter().cloned());
            if got.len() < PAGE {
                return Ok(all);
            }
        }
    };
    let mut rows = Vec::new();
    for some in cases.chunks(AT_ONCE) {
        rows.extend(diagnosed(
            &list("participants", PATIENT, some)?,
            &list("diagnoses", DIAGNOSIS, some)?,
        ));
    }
    Ok(columns(rows))
}

/// One row for each diagnosis, with what is said of its patient, and one for
/// each patient without any.
fn diagnosed(patients: &[Value], diagnoses: &[Value]) -> Vec<Named> {
    let id = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().trim().to_owned();
    let row = |patient: &Value, diagnosis: &Value| {
        let mut out = Named::new();
        flat("", patient, &mut out);
        flat("", diagnosis, &mut out);
        // `flat` leaves out names ending in `_id`.
        out.insert("participant_id".into(), id(patient, "participant_id"));
        out.insert("diagnosis_id".into(), id(diagnosis, "diagnosis_id"));
        out
    };
    let mut out = Vec::new();
    for p in patients {
        let mut of: Vec<&Value> = diagnoses
            .iter()
            .filter(|d| id(d, "participant_id") == id(p, "participant_id"))
            .collect();
        // The fuller record is named after the patient alone, so it is first.
        of.sort_by_key(|d| id(d, "diagnosis_id"));
        if of.is_empty() {
            out.push(row(p, &Value::Null));
        }
        out.extend(of.into_iter().map(|d| row(p, d)));
    }
    out
}

// ---- spreadsheets ----

fn part(zip: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<String, String> {
    let mut out = String::new();
    zip.by_name(name)
        .map_err(|e| format!("not a spreadsheet Patina can read ({name}: {e})"))?
        .take(LIMIT)
        .read_to_string(&mut out)
        .map_err(|e| format!("{name}: {e}"))?;
    Ok(out)
}

fn xml(text: &str) -> Result<roxmltree::Document<'_>, String> {
    roxmltree::Document::parse(text).map_err(|e| format!("not a spreadsheet Patina can read: {e}"))
}

fn tagged<'a>(
    n: roxmltree::Node<'a, 'a>,
    tag: &'static str,
) -> impl Iterator<Item = roxmltree::Node<'a, 'a>> {
    n.descendants().filter(move |x| x.tag_name().name() == tag)
}

/// The text of a cell or shared string, without the reading aids that some
/// languages put above it.
fn written(n: roxmltree::Node) -> String {
    tagged(n, "t")
        .filter(|t| t.parent().is_none_or(|p| p.tag_name().name() != "rPh"))
        .filter_map(|t| t.text())
        .collect()
}

/// The column of a cell, counted from 0: `AB12` is 27.
fn column_of(cell: &str) -> Option<usize> {
    let letters = cell.bytes().take_while(u8::is_ascii_uppercase);
    let n = letters.fold(0usize, |n, b| {
        n.saturating_mul(26) + usize::from(b - b'A') + 1
    });
    // The most a sheet can have.
    (1..=16384).contains(&n).then(|| n - 1)
}

/// One sheet of an `.xlsx` file. Rows count from 1, as the program shows
/// them. Dates come out as the number the file stores.
fn sheet(bytes: &[u8], name: &str, header: usize, first: usize) -> Result<Csv, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("not a spreadsheet Patina can read: {e}"))?;
    let book = part(&mut zip, "xl/workbook.xml")?;
    let book = xml(&book)?;
    let mut all = tagged(book.root(), "sheet");
    let found = all
        .find(|s| name.is_empty() || s.attribute("name") == Some(name))
        .ok_or_else(|| format!("there is no sheet {name}"))?;
    let id = found
        .attributes()
        .find(|a| a.name() == "id" && a.namespace().is_some())
        .map(|a| a.value())
        .ok_or("the sheet has no place in the file")?;
    let rels = part(&mut zip, "xl/_rels/workbook.xml.rels")?;
    let rels = xml(&rels)?;
    let target = tagged(rels.root(), "Relationship")
        .find(|r| r.attribute("Id") == Some(id))
        .and_then(|r| r.attribute("Target"))
        .ok_or("the sheet has no place in the file")?;
    let path = match target.strip_prefix('/') {
        Some(whole) => whole.to_owned(),
        None => format!("xl/{target}"),
    };
    let mut strings = Vec::new();
    if zip.index_for_name("xl/sharedStrings.xml").is_some() {
        let text = part(&mut zip, "xl/sharedStrings.xml")?;
        strings = tagged(xml(&text)?.root(), "si").map(written).collect();
    }
    let text = part(&mut zip, &path)?;
    let doc = xml(&text)?;

    let mut headers: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut at = 0;
    for r in tagged(doc.root(), "row") {
        at = r
            .attribute("r")
            .and_then(|n| n.parse().ok())
            .unwrap_or(at + 1);
        if at != header && at < first {
            continue;
        }
        let mut cells: Vec<String> = Vec::new();
        for c in r.children().filter(|c| c.tag_name().name() == "c") {
            let i = match c.attribute("r") {
                Some(place) => column_of(place).ok_or("a cell has no column")?,
                None => cells.len(),
            };
            let v = || {
                let v = c.children().find(|x| x.tag_name().name() == "v");
                v.and_then(|v| v.text()).unwrap_or_default()
            };
            let value = match c.attribute("t") {
                Some("s") => v()
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| strings.get(n).cloned())
                    .unwrap_or_default(),
                Some("inlineStr") => written(c),
                Some("e") => String::new(),
                _ => v().to_owned(),
            };
            if cells.len() <= i {
                cells.resize(i + 1, String::new());
            }
            cells[i] = value.trim().to_owned();
        }
        if at == header {
            headers = names(cells);
        } else if cells.iter().any(|c| !c.is_empty()) {
            rows.push(cells);
        }
    }
    if headers.is_empty() {
        return Err(format!("row {header} names no columns"));
    }
    for r in &mut rows {
        r.resize(headers.len(), String::new());
    }
    Ok(Csv { headers, rows })
}

/// Column names on one line each. A name used twice gets a number, since a
/// column is found by its name.
fn names(cells: Vec<String>) -> Vec<String> {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    cells
        .iter()
        .map(|c| {
            let name = c.split_whitespace().collect::<Vec<_>>().join(" ");
            if name.is_empty() {
                return name;
            }
            let n = seen.entry(name.clone()).or_default();
            *n += 1;
            if *n == 1 {
                name
            } else {
                format!("{name} ({n})")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use patina_core::clinical_import::published;

    use super::*;

    #[test]
    fn a_spreadsheet_is_read_by_the_place_of_its_cells() {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        for (name, text) in [
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="r"><sheets><sheet name="Notes" r:id="a"/><sheet name="Data" r:id="b"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<R><Relationship Id="a" Target="s1.xml"/><Relationship Id="b" Target="/xl/s2.xml"/></R>"#,
            ),
            ("xl/s1.xml", "<w/>"),
            (
                "xl/sharedStrings.xml",
                "<sst><si><t>Patient\nID</t></si><si><r><t>P</t></r><r><t>1</t></r><rPh><t>x</t></rPh></si></sst>",
            ),
            (
                "xl/s2.xml",
                r#"<w><row r="1"><c r="A1"><v>9</v></c></row>
                   <row r="2"><c r="A2" t="s"><v>0</v></c><c r="C2" t="inlineStr"><is><t>Age</t></is></c><c r="D2" t="str"><v>Age</v></c></row>
                   <row r="4"><c r="A4" t="s"><v>1</v></c><c r="D4"><v>61.5</v></c><c r="AA4"><v>7</v></c></row>
                   <row r="5"><c r="A5"/></row></w>"#,
            ),
        ] {
            z.start_file(name, o).unwrap();
            z.write_all(text.as_bytes()).unwrap();
        }
        let bytes = z.finish().unwrap().into_inner();
        let csv = sheet(&bytes, "Data", 2, 4).unwrap();
        assert_eq!(csv.headers, ["Patient ID", "", "Age", "Age (2)"]);
        assert_eq!(csv.rows, [["P1", "", "", "61.5"]]);
        assert!(sheet(&bytes, "Other", 2, 4).is_err());
        assert!(read(&bytes, "").is_err(), "the first sheet is empty");
        assert_eq!(read(b"a;b\n1;2\n", "").unwrap().headers, ["a", "b"]);
    }

    /// A Parquet file with a column of text and one of whole numbers.
    fn parquet_file(name: &str, rows: &[(Option<&str>, i64)]) -> Vec<u8> {
        use parquet::data_type::{ByteArray, ByteArrayType, Int64Type};
        use parquet::file::writer::SerializedFileWriter;
        let schema = format!(
            "message m {{ optional binary {name} (STRING); required int64 source_batch; }}"
        );
        let schema = parquet::schema::parser::parse_message_type(&schema).unwrap();
        let mut out = Vec::new();
        let mut w = SerializedFileWriter::new(&mut out, schema.into(), Default::default()).unwrap();
        let mut g = w.next_row_group().unwrap();
        let mut c = g.next_column().unwrap().unwrap();
        let text: Vec<ByteArray> = rows.iter().filter_map(|r| r.0.map(Into::into)).collect();
        let there: Vec<i16> = rows.iter().map(|r| r.0.is_some().into()).collect();
        c.typed::<ByteArrayType>()
            .write_batch(&text, Some(&there), None)
            .unwrap();
        c.close().unwrap();
        let mut c = g.next_column().unwrap().unwrap();
        let numbers: Vec<i64> = rows.iter().map(|r| r.1).collect();
        c.typed::<Int64Type>()
            .write_batch(&numbers, None, None)
            .unwrap();
        c.close().unwrap();
        g.close().unwrap();
        w.close().unwrap();
        out
    }

    #[test]
    fn a_table_in_several_parquet_files_is_one_table() {
        let read = |url: &str| match url {
            "a" => parquet(parquet_file("id", &[(Some("P1 "), 0), (None, 7)])),
            "b" => parquet(parquet_file("id", &[(Some("P2"), 1)])),
            "c" => parquet(parquet_file("other", &[(Some("P3"), 1)])),
            _ => parquet(b"<html>not found</html>".to_vec()),
        };
        let all = |urls: &[&str]| {
            let urls: Vec<String> = urls.iter().map(|u| (*u).to_owned()).collect();
            parts(&urls, read)
        };
        let csv = all(&["a", "b"]).unwrap();
        assert_eq!(csv.headers, ["id", "source_batch"]);
        assert_eq!(csv.rows, [["P1", "0"], ["", "7"], ["P2", "1"]]);
        let e = all(&["a", "c"]).unwrap_err();
        assert!(e.contains("other columns"), "{e}");
        let e = all(&["a", "d"]).unwrap_err();
        assert!(e.contains("not a table Patina can read"), "{e}");
    }

    #[test]
    fn the_primary_diagnosis_is_taken_and_not_a_later_event() {
        let case = json!({
            "id": "0-0", "submitter_id": "TCGA-1", "disease_type": "Adenomas",
            "project": {"project_id": "TCGA-KIRC"},
            "demographic": {"vital_status": "Dead", "days_to_death": 224, "demographic_id": "u"},
            "diagnoses": [
                {"diagnosis_is_primary_disease": false, "tumor_grade": "G1", "days_to_last_follow_up": 300},
                {"diagnosis_is_primary_disease": true, "tumor_grade": "G4", "state": "released",
                 "updated_datetime": "2025-12-08", "year_of_diagnosis": 2004},
            ],
            "follow_ups": [
                {"days_to_follow_up": 144, "progression_or_recurrence": "No"},
                {"days_to_follow_up": null, "progression_or_recurrence": "Yes"},
            ],
        });
        let p = patient(&case);
        assert_eq!(p["diagnoses.tumor_grade"], "G4");
        assert_eq!(p["demographic.days_to_death"], "224");
        assert_eq!(p["last_contact_days"], "300");
        assert_eq!(p["any_progression_or_recurrence"], "Yes");
        let own = |k: &&String| {
            k.contains("datetime") || k.contains("state") || k.contains("demographic_id")
        };
        assert_eq!(p.keys().find(own), None);
        // Which of several is the primary one has to be said.
        let mut unclear = case.clone();
        unclear["diagnoses"][1]["diagnosis_is_primary_disease"] = Value::Null;
        assert!(!patient(&unclear).contains_key("diagnoses.tumor_grade"));
    }

    #[test]
    fn a_patient_of_the_general_commons_has_a_row_for_each_diagnosis() {
        let patients = json!([
            {"participant_id": "HTA9_1", "sex": "Female", "race": null},
            {"participant_id": "HTA9_4", "sex": "Female", "race": "White"},
        ]);
        let diagnoses = json!([
            {"participant_id": "HTA9_1", "diagnosis_id": "HTA9_1_diag", "tumor_grade": null},
            {"participant_id": "HTA9_1", "diagnosis_id": "HTA9_1", "tumor_grade": "G3"},
            {"participant_id": "HTA9_7", "diagnosis_id": "HTA9_7", "tumor_grade": "G1"},
        ]);
        let csv = columns(diagnosed(
            patients.as_array().unwrap(),
            diagnoses.as_array().unwrap(),
        ));
        assert_eq!(
            csv.headers,
            [
                "diagnosis_id",
                "participant_id",
                "race",
                "sex",
                "tumor_grade"
            ]
        );
        assert_eq!(
            csv.rows,
            [
                ["HTA9_1", "HTA9_1", "", "Female", "G3"],
                ["HTA9_1_diag", "HTA9_1", "", "Female", ""],
                ["", "HTA9_4", "White", "Female", ""],
            ]
        );
    }

    #[test]
    fn every_tcga_study_of_the_catalog_has_its_clinical_tables() {
        let mut ids: Vec<String> = crate::builtin()
            .iter()
            .map(|e| e.id.clone())
            .filter(|id| id.starts_with("tcga-"))
            .collect();
        ids.sort();
        for p in published().iter().filter(|p| p.format == Format::Gdc) {
            assert_eq!(p.datasets, ids, "{}", p.id);
        }
        let known: Vec<String> = crate::builtin().iter().map(|e| e.id.clone()).collect();
        for d in published().iter().flat_map(|p| &p.datasets) {
            assert!(known.contains(d), "{d} is not in the catalog");
        }
    }

    /// Each study without patient data says what to do next, and stops
    /// saying it once a table has one of its patients.
    #[test]
    fn what_a_project_lacks_is_said() {
        use patina_core::clinical::Row;
        use patina_core::project::KeyValue;
        let slide = |source: &str, case: &str| Slide {
            metadata: vec![KeyValue {
                source: source.into(),
                key: CASE_KEY.into(),
                value: case.into(),
            }],
            ..Slide::default()
        };
        let slides = [
            slide("catalog:tcga-kirc", "TCGA-CJ-6033"),
            slide("catalog:camelyon16", "tumor_001"),
            slide("user", "Private 7"),
        ];
        let tools = Tools {
            add_published: "ADD",
            import: "IMPORT",
        };
        let entries = crate::builtin();
        let ask = |tables: &[Table]| missing(&slides, tables, &entries, &tools);
        let all = ask(&[]);
        assert_eq!(all.len(), 3, "{all:?}");
        let of = |study: &Value| all.iter().find(|m| m["study"] == *study).unwrap();
        // Its own slides: ask the person, and name nobody.
        let own = of(&Value::Null);
        assert!(own["next"].as_str().unwrap().contains("Ask the person"));
        assert!(!own.to_string().contains("Private 7"), "{own}");
        let known = of(&json!("tcga-kirc"));
        assert_eq!(known["published"], json!(["tcga-patients", "tcga-samples"]));
        assert!(known["next"].as_str().unwrap().contains("ADD"));
        let unknown = of(&json!("camelyon16"));
        assert_eq!(unknown["example_cases"], json!(["tumor_001"]));
        assert!(unknown["next"].as_str().unwrap().contains("IMPORT"));
        assert_ne!(unknown["page"], "");

        let table = Table {
            reach: Reach {
                catalog: vec!["camelyon16".into()],
            },
            rows: vec![Row {
                patient: "Tumor_001".into(),
                sample: String::new(),
                values: Vec::new(),
            }],
            ..Table::default()
        };
        let left = ask(&[table]);
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(left.iter().all(|m| m["study"] != "camelyon16"));
    }

    /// Reads every published table from its publisher. Needs the network:
    /// `cargo test -p patina-catalog clinical -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads from the publishers"]
    fn the_published_tables_still_read() {
        use patina_core::clinical::{SAMPLE_KEY, patients};
        use patina_core::project::{KeyValue, Slide};
        for p in published() {
            let ask = [
                "TCGA-CJ-6033".to_owned(),
                "TCGA-3Z-A93Z".into(),
                "HTA9_2".into(),
                "HTA12_22".into(),
            ];
            let csv = fetch(p, &ask).unwrap_or_else(|e| panic!("{e}"));
            let i = csv.headers.iter().position(|h| *h == p.patient).unwrap();
            let sample = p
                .sample
                .as_ref()
                .and_then(|s| csv.headers.iter().position(|h| h == s));
            // A slide for each row.
            let slides: Vec<Slide> = csv
                .rows
                .iter()
                .enumerate()
                .map(|(n, r)| {
                    let kv = |key: &str, value: String| KeyValue {
                        source: format!("catalog:{}", p.datasets[0]),
                        key: key.into(),
                        value,
                    };
                    let mut metadata = vec![kv("Case", format!("{}{}", p.before, r[i]))];
                    if let Some(s) = sample {
                        metadata.push(kv(SAMPLE_KEY, r[s].clone()));
                    }
                    Slide {
                        id: n.to_string(),
                        metadata,
                        ..Slide::default()
                    }
                })
                .collect();
            let (plan, table) = p.read(csv, &slides).unwrap_or_else(|e| panic!("{e}"));
            table.check().unwrap();
            println!("\n{}: {} rows, {} patients", p.id, plan.rows, plan.patients);
            assert_eq!(plan.matched, plan.patients);
            for f in &plan.columns {
                println!(
                    "  {:<16} {:>5} fit {:>5} not stated {:>5} do not fit {:?}  ({})",
                    f.column.field,
                    f.fits,
                    f.missing,
                    f.unfit,
                    f.unfit_values,
                    f.column.source.chars().take(50).collect::<String>(),
                );
            }
            assert!(!patients(&[table], &slides).is_empty());
        }
    }

    /// Every HTAN patient with slides in the catalog is in HTAN's tables,
    /// and the values that would mislead are not taken. Needs the network,
    /// as the test above.
    #[test]
    #[ignore = "reads from the publishers"]
    fn the_htan_tables_have_every_patient_with_slides() {
        use patina_core::clinical::{Patient, patients};
        let mut slides = Vec::new();
        for study in &published_table("htan-patients").datasets {
            slides.extend(slides_of(study));
        }
        let (told, tables) = add_published(&slides, &[]).unwrap();
        assert_eq!((told.len(), tables.len()), (9, 9), "{told:#?}");
        for t in told {
            // Vanderbilt has no family history for 15, WUSTL no molecular tests.
            let matched = match t["table"].as_str().unwrap() {
                "htan-family-history" => 69 - 15,
                "htan-molecular-tests" => 69 - 21,
                "htan-vanderbilt-polyps-discovery" => 27,
                "htan-vanderbilt-polyps-validation" => 2,
                _ => 69,
            };
            let plan = &t["plan"];
            assert_eq!(plan["matched"], matched, "{t}");
            for c in plan["columns"].as_array().unwrap() {
                assert_eq!(c["unfit"], 0, "{c}");
            }
        }
        let all = patients(&tables, &slides);
        assert_eq!(all.len(), 69);
        let of = |p: &Patient, field: &str| {
            let v = p.values.iter().find(|v| v.field == field)?;
            assert!(v.differs.is_empty(), "{}: {v:?}", p.id);
            v.value.clone()
        };
        for f in clinical::fields() {
            let n = all.iter().filter(|p| of(p, &f.id).is_some()).count();
            if n > 0 {
                println!("{:<16} {n}", f.id);
            }
        }
        for p in &all {
            // Two of Vanderbilt's patients have none, and not an age of 0.
            match of(p, "age").map(|a| a.parse::<f64>().unwrap()) {
                Some(age) => assert!((18.0..100.0).contains(&age), "{}: {age}", p.id),
                None => assert!(["HTA11_4781", "HTA11_4814"].contains(&&*p.id), "{}", p.id),
            }
            assert_eq!(of(p, "survival-days"), None);
        }
        let relapsed = all
            .iter()
            .filter(|p| p.study == "htan-wustl" && of(p, "recurrence").as_deref() == Some("yes"));
        assert_eq!(relapsed.count(), 8);
    }

    /// The same for the HTAN images on Synapse and at the General Commons,
    /// whose patients are in the General Commons.
    #[test]
    #[ignore = "reads from the publishers"]
    fn the_htan_images_have_their_patients_from_the_general_commons() {
        use patina_core::clinical::patients;
        let mut slides = Vec::new();
        let ids = ["duke", "image-study", "images", "ohsu", "visium"];
        for id in ids.map(|id| format!("htan-commons-{id}")) {
            for study in &published_table(&id).datasets {
                slides.extend(slides_of(study));
            }
        }
        let (told, tables) = add_published(&slides, &[]).unwrap();
        assert_eq!((told.len(), tables.len()), (5, 5), "{told:#?}");
        let matched: Vec<_> = told.iter().map(|t| &t["plan"]["matched"]).collect();
        assert_eq!(matched, [765, 311, 85, 33, 119]);
        for c in told
            .iter()
            .flat_map(|t| t["plan"]["columns"].as_array().unwrap())
        {
            assert_eq!(c["unfit"], 0, "{c}");
        }
        let all = patients(&tables, &slides);
        let with = |study: &str, field: &str| {
            all.iter()
                .filter(|p| p.study == study)
                .filter(|p| {
                    p.values
                        .iter()
                        .any(|v| v.field == field && v.value.is_some())
                })
                .count()
        };
        for f in clinical::fields() {
            let n: Vec<_> = tables
                .iter()
                .flat_map(|t| &t.reach.catalog)
                .map(|d| (d.trim_start_matches("htan-"), with(d, &f.id)))
                .collect();
            if n.iter().any(|(_, n)| *n > 0) {
                println!("{:<16} {n:?}", f.id);
            }
        }
        // Vanderbilt's ages are 0 or 18 for everyone, so they are none.
        assert_eq!(with("htan-visium-vanderbilt", "age"), 0);
        assert_eq!(with("htan-visium-lung", "age"), 8);
        // One of the two sources says this patient is dead and one alive.
        assert_eq!(with("htan-em-overviews", "vital-status"), 0);
        assert_eq!(with("htan-em-stacks", "diagnosis"), 11);
        // Its two lists disagree on most of these.
        assert_eq!(with("htan-duke-cores", "diagnosis"), 0);
    }

    /// The tables copied into the repository: every patient and slide of these
    /// images is found, and each slide has its own specimen's words.
    #[test]
    fn the_copied_htan_tables_have_every_patient_and_slide() {
        use patina_core::clinical::{Patient, patients};
        let copies: Vec<_> = published().iter().filter(|p| !p.copy.is_empty()).collect();
        assert_eq!(copies.len(), 4);
        let mut slides = Vec::new();
        for study in &published_table("htan-portal-patients").datasets {
            slides.extend(slides_of(study));
        }
        let mut tables = Vec::new();
        for p in copies {
            let (plan, table) = p.read(fetch(p, &[]).unwrap(), &slides).unwrap();
            assert_eq!(plan.matched, plan.patients, "{}", p.id);
            for c in &plan.columns {
                println!(
                    "{} {} {} {} {:?}",
                    p.id, c.column.field, c.fits, c.unfit, c.unfit_values
                );
                assert_eq!(c.unfit, 0, "{} {:?}", p.id, c.unfit_values);
            }
            tables.push(table);
        }
        let all = patients(&tables, &slides);
        // A patient counts once for each set of images: 179 + 6 + 56 + 50 + 65.
        assert_eq!((slides.len(), all.len()), (1536, 356));
        let said = |v: &[patina_core::clinical::Value], field: &str| {
            v.iter()
                .find(|v| v.field == field)
                .and_then(|v| v.value.clone())
        };
        for f in clinical::fields() {
            let mut n: BTreeMap<&str, (usize, BTreeSet<&str>)> = BTreeMap::new();
            for p in &all {
                let of = n.entry(&p.study).or_default();
                of.0 += usize::from(said(&p.values, &f.id).is_some());
                let samples = p.samples.iter();
                let samples = samples.filter(|s| said(&s.values, &f.id).is_some());
                of.1.extend(samples.flat_map(|s| &s.slides).map(|s| &**s));
            }
            let n = n.iter().map(|(study, n)| (study, n.0, n.1.len()));
            println!("{:<16} patients, slides: {:?}", f.id, n.collect::<Vec<_>>());
        }
        let of = |id: &str| -> &Patient { all.iter().find(|p| p.id == id).unwrap() };
        // Had no age, diagnosis or stage before.
        let p = of("HTA3_80200");
        assert_eq!(said(&p.values, "stage").as_deref(), Some("IA"));
        // Placeholders are no age.
        assert_eq!(said(&of("HTA11_10711").values, "age"), None);
        assert_eq!(said(&of("HTA5_1043").values, "age"), None);
        // The specimen the portal calls Premalignant was graded normal.
        let p = of("HTA3_0001");
        let s = p
            .samples
            .iter()
            .find(|s| s.id.ends_with("00897BX"))
            .unwrap();
        assert_eq!(said(&s.values, "diagnosis").as_deref(), Some("normal"));
        assert_eq!(said(&s.values, "sample-type"), None);
        // Biopsies of one patient, listed as five patients before.
        assert!(!all.iter().any(|p| p.id.starts_with("HTA3_50412_")));
    }

    /// The slides of a study's table that name their patient.
    fn slides_of(study: &str) -> Vec<Slide> {
        use patina_core::project::KeyValue;
        let list = format!(
            "{}/../../catalog/tables/{study}.tsv",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(list).unwrap();
        let mut lines = text.lines().filter(|l| !l.starts_with('#'));
        let names = lines.next().unwrap().split('\t');
        let names: Vec<&str> = names.collect();
        let at = |c: &str| names.iter().position(|n| *n == c);
        let (case, name) = (at("case").unwrap(), at("slide").unwrap());
        let slide = |l: &str| Slide {
            name: l.split('\t').nth(name).unwrap().to_owned(),
            id: l.split('\t').next().unwrap().to_owned(),
            metadata: vec![KeyValue {
                source: format!("catalog:{study}"),
                key: CASE_KEY.into(),
                value: l.split('\t').nth(case).unwrap().to_owned(),
            }],
            ..Slide::default()
        };
        lines
            .map(slide)
            .filter(|s| s.value(CASE_KEY).is_some_and(|c| !c.is_empty()))
            .collect()
    }

    fn published_table(id: &str) -> &'static Published {
        published().iter().find(|p| p.id == id).unwrap()
    }
}
