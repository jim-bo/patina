//! `patina-server training-set` and `training-tiles`: freeze a list of tiles
//! from slides, and stream them to a program that trains a network
//! (`training/patina_tiles.py`). See `docs/training.md`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use patina_analysis::fluorescence::{Channel, Fluorescence};
use patina_analysis::training::{
    Balance, Classes, Cut, Entry, Order, Outline, Steps, TrainingSet, stream,
};
use patina_core::{CachedSource, TileSource};
use serde_json::Value;

use crate::governance::{Class, Tag};

type Result<T> = std::result::Result<T, String>;

pub const SET_USAGE: &str = "\
Freeze a training set: which slides, where their tissue is, who is held out.

  patina-server training-set --slides LIST.csv --out SET.json [options]

LIST.csv has a column `uri` (a file or a slide address) and may have `id`,
`patient`, `group` (what to balance by, such as the organ) and `data`
(identified, limited, deidentified or public), with `sensitive` (yes or no) beside
it. With a column `held_out` (yes
or no) the list says who is held out, as published test sets do. With
--classes, a column `outlines` names a GeoJSON file of each slide's outlines,
and `complete` (yes or no) says whether everything on it was outlined. A column
`pixel_size_um` is for files that don't say theirs, or say it wrong.

Slides on a Patina server have addresses with /api/v1/images/ in them. They are
read from there with the account of the token in PATINA_TOKEN, when PATINA_SERVER
is that server's address.

  --storage FILE   storage locations, for loc:// addresses
  --tile N         tile side in pixels (default 224)
  --pixel-size UM  microns per pixel (default 0.5)
  --min-tissue F   the part of a tile that has to be tissue (default 0.25)
  --every-level    draw tiles at any place and from every level of the slides as
                   stored, as Midnight and OpenMidnight do, where more than 60%
                   has the colours of stained tissue. --pixel-size and
                   --min-tissue then only say how tissue is looked for
  --channels LIST  for fluorescence slides: the channels to train on and the
                   intensity of each that counts as full, as
                   \"DAPI=200,CD8=200\". Slides without one of them are left
                   out. Tiles are then found by how bright they are, not with
                   --min-tissue
  --subtract NAME  a channel to take away from each of those, such as the one
                   of autofluorescence
  --classes LIST   take only tiles inside outlines of these classes, as
                   \"Tumor,Stroma\", and label them. Drafts nobody approved
                   are not used
  --cover F        the part of a tile that outlines of its class have to cover
                   (default 0.75). A tile that two classes cover is left out
  --rest NAME      which of the classes is all tissue that no outline reaches
                   into. Slides whose outlines are not complete give none
  --held-out F     the part of the patients held out for testing (default 0.1)";

pub const TILES_USAGE: &str = "\
Stream a training set's tiles to standard output, for a training program.

  patina-server training-tiles --set SET.json [options]

  --storage FILE   storage locations, for loc:// addresses
  --held-out       the held-out tiles: each once, one slide after another,
                   or drawn as training tiles are when --balance is given
  --pick FILE      these tiles, in this order: a JSON list of [slide, tile],
                   the slide's number in the set and the tile's on it
  --balance WHAT   draw tiles, slides or groups equally often (default tiles)
  --seed N         another seed, another order (default 0)
  --rank N --world N   this process of so many; each gets its own steps
  --start N        go on at this step (counted over all processes)
  --end N          stop before this step (default: go on for ever)

Every core reads tiles; set RAYON_NUM_THREADS for fewer.";

/// The options after the command: `--name value`, and the flags named.
struct Options<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Options<'a> {
    fn read(args: &'a [String], known: &[&str], flags: &[&str], usage: &str) -> Result<Self> {
        let mut out = Vec::new();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let name = a.strip_prefix("--").unwrap_or_default();
            if flags.contains(&name) {
                out.push((name, ""));
            } else if known.contains(&name) {
                let v = it.next().ok_or_else(|| format!("{a} needs a value"))?;
                out.push((name, v.as_str()));
            } else {
                return Err(format!("unknown option {a}\n\n{usage}"));
            }
        }
        Ok(Self(out))
    }

    fn get(&self, name: &str) -> Option<&'a str> {
        let mut last = self.0.iter().rev();
        last.find(|(n, _)| *n == name).map(|(_, v)| *v)
    }

    fn number<T: std::str::FromStr>(&self, name: &str) -> Result<Option<T>> {
        let v = self.get(name).map(str::parse).transpose();
        v.map_err(|_| format!("--{name} takes a number"))
    }
}

fn storage(o: &Options) -> Result<()> {
    if let Some(file) = o.get("storage") {
        let all = patina_slide::locations::load_file(Path::new(file));
        patina_slide::locations::set(all.map_err(|e| e.to_string())?);
    }
    Ok(())
}

/// Encoded tiles kept in memory of each slide read from a server.
const FROM_SERVER: usize = 8 << 20;

/// Whether an address is that of a slide on a Patina server.
fn on_a_server(uri: &str) -> bool {
    patina_remote::is_url(uri) && uri.contains("/api/v1/images/")
}

fn open(uri: &str) -> Result<Arc<dyn TileSource>> {
    if !on_a_server(uri) {
        return crate::server::open_uri(uri).map_err(|e| e.to_string());
    }
    // The token is for that server only, whatever the list says.
    let said = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    let server = said("PATINA_SERVER").map(|s| format!("{}/", s.trim_end_matches('/')));
    let (Some(server), Some(token)) = (server, said("PATINA_TOKEN")) else {
        return Err("it is on a Patina server: set PATINA_SERVER and PATINA_TOKEN".into());
    };
    if !uri.starts_with(&server) {
        return Err(format!("it is not on {server}"));
    }
    let ca_pem = said("PATINA_CA_CERT").map(std::fs::read).transpose();
    let to = patina_remote::ConnectOptions {
        ca_pem: ca_pem.map_err(|e| format!("PATINA_CA_CERT: {e}"))?,
    };
    let agent = patina_remote::http::Agent::new(&to).map_err(|e| e.to_string())?;
    let slide = patina_remote::HttpSource::connect_with(uri, agent, Some(token));
    let slide = slide.map_err(|e| e.to_string())?;
    Ok(Arc::new(CachedSource::new(slide, FROM_SERVER)))
}

/// The slides listed in a CSV file, and the strictest tag among them.
fn listed(path: &Path) -> Result<(Vec<Entry>, Tag)> {
    let e = |e: String| format!("{}: {e}", path.display());
    let text = std::fs::read_to_string(path).map_err(|x| e(x.to_string()))?;
    let csv = patina_core::metadata_csv::parse(&text).map_err(e)?;
    let column = |name: &str| {
        let mut all = csv.headers.iter();
        all.position(|h| h.trim().eq_ignore_ascii_case(name))
    };
    let uri = column("uri").ok_or_else(|| e("no column uri".into()))?;
    let [id, patient, group, data, held] =
        ["id", "patient", "group", "data", "held_out"].map(column);
    let [outlines, complete, um] = ["outlines", "complete", "pixel_size_um"].map(column);
    let sensitive = column("sensitive");
    let yes_no = |name: &str, v: Option<String>| match v.as_deref() {
        None => Ok(None),
        Some("yes" | "true" | "1") => Ok(Some(true)),
        Some("no" | "false" | "0") => Ok(Some(false)),
        Some(v) => Err(e(format!("{name} is yes or no, not {v:?}"))),
    };
    // Files are found from the list's folder.
    let base = path.parent().unwrap_or(Path::new(""));
    let mut strictest = Tag {
        class: Class::Public,
        sensitive: false,
    };
    let mut entries = Vec::new();
    for row in &csv.rows {
        let get = |c: Option<usize>| {
            let v = c.and_then(|c| row.get(c)).map(|v| v.trim().to_owned());
            v.filter(|v| !v.is_empty())
        };
        let Some(uri) = get(Some(uri)) else { continue };
        // What a server knows of its slides is not in their address.
        let server = on_a_server(&uri);
        let place = if server {
            Tag {
                class: Class::Identified,
                sensitive: false,
            }
        } else {
            Tag::of_place(&uri)
        };
        let sensitive = yes_no("sensitive", get(sensitive))?.unwrap_or(false);
        let tag = match get(data) {
            None => Tag {
                sensitive: sensitive || place.sensitive,
                ..place
            },
            Some(c) => {
                let class = Class::parse(&c).ok_or_else(|| {
                    e(format!(
                        "{c:?} is not identified, limited, deidentified or public"
                    ))
                })?;
                let said = Tag { class, sensitive };
                // Nothing else says what a plain file is. A storage
                // location does, and the list can only be stricter.
                if uri.contains("://") && !server {
                    said.stricter(place)
                } else {
                    said
                }
            }
        };
        strictest = strictest.stricter(tag);
        let uri = if uri.contains("://") || uri.starts_with("patina:") {
            uri
        } else {
            let file = std::path::absolute(base.join(&uri)).map_err(|x| e(x.to_string()))?;
            file.display().to_string()
        };
        entries.push(Entry {
            id: get(id).unwrap_or_else(|| crate::db::image_id(&uri)),
            uri,
            patient: get(patient),
            group: get(group),
            held_out: yes_no("held_out", get(held))?,
            incomplete: yes_no("complete", get(complete))? == Some(false),
            pixel_size_um: match get(um) {
                None => None,
                Some(v) => match v.parse() {
                    Ok(um) if um > 0.0 => Some(um),
                    _ => return Err(e(format!("pixel_size_um is a number above 0, not {v:?}"))),
                },
            },
            outlines: get(outlines).map(|f| areas(&base.join(f))).transpose()?,
        });
    }
    Ok((entries, strictest))
}

/// The areas in a GeoJSON file that have a class, but for drafts nobody
/// approved: nothing learns from those.
fn areas(path: &Path) -> Result<Vec<Outline>> {
    let e = |e: String| format!("{}: {e}", path.display());
    let text = std::fs::read_to_string(path).map_err(|x| e(x.to_string()))?;
    let json = serde_json::from_str(&text).map_err(|x| e(x.to_string()))?;
    let (all, _) = patina_core::geojson::parse(&json).map_err(e)?;
    let draft = patina_core::pixel_classifier::DRAFT;
    let used = all
        .into_iter()
        .filter(|a| a.extra.get(draft).is_none_or(Value::is_null));
    let areas = used.filter_map(|a| Some((a.class?, a.shape.to_multi_polygon()?)));
    Ok(areas.collect())
}

/// `NAME=WHITE,NAME=WHITE`.
fn channels(list: &str) -> Result<Vec<Channel>> {
    let one = |c: &str| {
        let (name, white) = c.rsplit_once('=')?;
        let white = white.trim().parse().ok()?;
        let name = name.trim().to_owned();
        (!name.is_empty()).then_some(Channel { name, white })
    };
    let read = |c: &str| {
        one(c).ok_or_else(|| {
            format!("--channels takes NAME=INTENSITY, with commas between, not {c:?}")
        })
    };
    list.split(',').map(read).collect()
}

/// `patina-server training-set`.
pub fn set(args: &[String]) -> Result<()> {
    let known = [
        "slides",
        "out",
        "storage",
        "tile",
        "pixel-size",
        "min-tissue",
        "held-out",
        "channels",
        "subtract",
        "classes",
        "cover",
        "rest",
    ];
    let o = Options::read(args, &known, &["every-level"], SET_USAGE)?;
    let need = |name: &str| {
        let v = o.get(name).map(PathBuf::from);
        v.ok_or_else(|| format!("--{name} is needed\n\n{SET_USAGE}"))
    };
    let (list, out) = (need("slides")?, need("out")?);
    storage(&o)?;
    let (entries, tag) = listed(&list)?;
    let subtract = o.get("subtract").map(str::to_owned);
    let fluorescence = match o.get("channels") {
        Some(list) => Some(Fluorescence {
            channels: channels(list)?,
            subtract,
        }),
        None if subtract.is_some() => return Err("--subtract goes with --channels".into()),
        None => None,
    };
    let cover = o.number("cover")?;
    let rest = o.get("rest").map(str::to_owned);
    let classes = match o.get("classes") {
        Some(list) => Some(Classes {
            names: list.split(',').map(|n| n.trim().to_owned()).collect(),
            cover: cover.unwrap_or(0.75),
            rest,
        }),
        None if cover.is_some() || rest.is_some() => {
            return Err("--cover and --rest go with --classes".into());
        }
        None => None,
    };
    let cut = Cut {
        tile: o.number("tile")?.unwrap_or(224),
        pixel_size_um: o.number("pixel-size")?.unwrap_or(0.5),
        min_tissue: o.number("min-tissue")?.unwrap_or(0.25),
        every_level: o.get("every-level").is_some(),
        fluorescence,
        classes,
    };
    let part = o.number("held-out")?.unwrap_or(0.1);
    let all = entries.len();
    let done = |n: usize| {
        if n.is_multiple_of(100) {
            eprintln!("{n} of {all} slides");
        }
    };
    let (set, left) = TrainingSet::freeze(&entries, cut, part, &tag.to_string(), &open, &done)?;
    set.write(&out)?;
    for (id, why) in &left {
        eprintln!("left out {id}: {why}");
    }
    let unknown = set.slides.iter().filter(|s| s.patient.is_none()).count();
    if unknown > 0 {
        eprintln!(
            "{unknown} slides name no patient: if two are of one patient, one may be \
             trained on and the other held out"
        );
    }
    let slides = |held: bool| set.slides.iter().filter(|s| s.held_out == held).count();
    let what = if set.cut.every_level {
        "levels"
    } else {
        "tiles"
    };
    println!(
        "{}: {} {what} of {} slides to train on, {} of {} held out, {} data",
        set.id,
        set.tiles(false),
        slides(false),
        set.tiles(true),
        slides(true),
        set.data
    );
    let on = set.tiles_by_class(false);
    for ((class, on), (_, out)) in on.iter().zip(set.tiles_by_class(true)) {
        println!("  {class}: {on} tiles to train on, {out} held out");
    }
    Ok(())
}

/// `patina-server training-tiles`.
pub fn tiles(args: &[String]) -> Result<()> {
    let known = [
        "set", "storage", "balance", "seed", "rank", "world", "start", "end", "pick",
    ];
    let o = Options::read(args, &known, &["held-out"], TILES_USAGE)?;
    let set = o
        .get("set")
        .ok_or_else(|| format!("--set is needed\n\n{TILES_USAGE}"))?;
    storage(&o)?;
    let set = TrainingSet::read(Path::new(set))?;
    let held_out = o.get("held-out").is_some();
    let order = match o.get("pick") {
        Some(_) if held_out || o.get("balance").is_some() => {
            return Err(
                "--pick says which tiles, so it goes without --held-out and --balance".into(),
            );
        }
        Some(file) => {
            let e = |e: String| format!("{file}: {e}");
            let text = std::fs::read_to_string(file).map_err(|x| e(x.to_string()))?;
            let tiles = serde_json::from_str(&text).map_err(|x| e(x.to_string()))?;
            Order::listed(&set, tiles)?
        }
        None => {
            let balance = o.get("balance").map_or(Ok(Balance::Tiles), str::parse)?;
            Order::new(&set, held_out, balance, o.number("seed")?.unwrap_or(0))?
        }
    };
    let steps = Steps {
        start: o.number("start")?.unwrap_or(0),
        end: o.number("end")?,
        rank: o.number("rank")?.unwrap_or(0),
        world: o.number("world")?.unwrap_or(1),
    };
    let mut out = std::io::stdout().lock();
    let in_turn = o.get("pick").is_some() || held_out && o.get("balance").is_none();
    stream(&set, &order, in_turn, steps, &open, &mut out)
}
