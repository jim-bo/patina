//! The `channels.*` view commands: named channel sets, such as "Immune 1",
//! shown with one tap. Views come with a catalog dataset (read from the
//! publisher's Minerva story) or are saved here from what is on screen;
//! they are kept with the slide's display settings. See
//! [`patina_core::views`].

use patina_api::{Command, CommandResult, Menu, Registry, Viewer};
use patina_core::{ChannelView, Channels};
use serde_json::{Value, json};

fn channel_names(v: &dyn Viewer) -> Vec<String> {
    match v.slide_info().map(|i| &i.channels) {
        Some(Channels::Multi { channels, .. }) => channels.iter().map(|c| c.name.clone()).collect(),
        _ => Vec::new(),
    }
}

/// The view whose channels and colours are exactly what is on screen.
pub fn current(
    views: &[ChannelView],
    names: &[String],
    displays: &[patina_core::ChannelDisplay],
) -> Option<String> {
    views
        .iter()
        .find(|x| {
            let picks = x.resolve(names);
            !picks.is_empty()
                && displays.iter().enumerate().all(|(i, d)| {
                    match picks.iter().find(|(j, _)| *j == i) {
                        Some((_, c)) => d.visible && d.color == *c,
                        None => !d.visible,
                    }
                })
        })
        .map(|x| x.name.clone())
}

/// Show the view called `name` (case does not matter).
pub fn show(v: &mut dyn Viewer, name: &str) -> CommandResult {
    let names = channel_names(v);
    let views = v.channel_views();
    let view = views
        .iter()
        .find(|x| x.name.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| {
            let have: Vec<&str> = views
                .iter()
                .filter(|x| x.fits(&names))
                .map(|x| x.name.as_str())
                .collect();
            if have.is_empty() {
                "this slide has no channel views".to_string()
            } else {
                format!("no view {name:?}; the slide has {}", have.join(", "))
            }
        })?;
    let mut d = v.channel_displays();
    if !view.apply(&names, &mut d) {
        return Err(format!(
            "none of the markers of {:?} are on this slide",
            view.name
        ));
    }
    v.set_channel_displays(d)?;
    Ok(json!({
        "view": view.name,
        "shown": view.resolve(&names).iter().map(|(i, _)| names[*i].clone()).collect::<Vec<_>>(),
        "missing": view.missing(&names),
    }))
}

fn need_name(args: &Value) -> Result<String, String> {
    args["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "name is required".into())
}

pub fn register(r: &mut Registry) {
    r.add(
        Command::with_args(
            "channels.views",
            "List channel views",
            Menu::View,
            json!({"type": "object", "properties": {}}),
            |v, _| {
                let names = channel_names(v);
                let views = v.channel_views();
                let on = current(&views, &names, &v.channel_displays());
                let list: Vec<Value> = views
                    .iter()
                    .map(|x| {
                        json!({
                            "name": x.name,
                            "markers": x.channels.iter().map(|c| &c.marker).collect::<Vec<_>>(),
                            "fits": x.fits(&names),
                            "missing": x.missing(&names),
                            "source": x.source,
                            "published": x.published,
                            "about": x.about,
                            "shown": on.as_deref() == Some(x.name.as_str()),
                        })
                    })
                    .collect();
                Ok(json!({ "views": list }))
            },
        )
        .needs_slide()
        .on_pane()
        .read_only()
        .hidden()
        .describe(
            "List the open slide's channel views (named channel sets such as \"Immune 1\"): \
             their markers, whether they fit this slide's channels, markers it lacks, where \
             they came from and which one is on screen.",
        ),
    );
    r.add(
        Command::with_args(
            "channels.view",
            "Show channel view",
            Menu::View,
            json!({"type": "object", "properties": {
                "name": {"type": "string", "description": "The view's name, such as \"Immune 1\" (channels.views lists them)"}
            }, "required": ["name"]}),
            |v, args| show(v, &need_name(args)?),
        )
        .needs_slide()
        .on_pane()
        .hidden()
        .describe(
            "Show a channel view: its channels on in its colours and every other channel off \
             (ranges stay as they are).",
        ),
    );
    r.add(
        Command::with_args(
            "channels.save-view",
            "Save channel view",
            Menu::View,
            json!({"type": "object", "properties": {
                "name": {"type": "string", "description": "Name for the view; one with the same name is replaced"}
            }, "required": ["name"]}),
            |v, args| {
                let name = need_name(args)?;
                let names = channel_names(v);
                let view = ChannelView::from_displays(&name, &names, &v.channel_displays());
                if view.channels.is_empty() {
                    return Err("no channels are shown: show the ones the view should have".into());
                }
                let mut views = v.channel_views();
                let markers: Vec<String> = view.channels.iter().map(|c| c.marker.clone()).collect();
                match views.iter_mut().find(|x| x.name.eq_ignore_ascii_case(&name)) {
                    Some(x) => *x = view,
                    None => views.push(view),
                }
                v.set_channel_views(views)?;
                Ok(json!({ "view": name, "markers": markers }))
            },
        )
        .needs_slide()
        .on_pane()
        .hidden()
        .describe("Save the channels shown now, with their colours, as a named view of this slide."),
    );
    r.add(
        Command::with_args(
            "channels.delete-view",
            "Delete channel view",
            Menu::View,
            json!({"type": "object", "properties": {
                "name": {"type": "string", "description": "The view to delete"}
            }, "required": ["name"]}),
            |v, args| {
                let name = need_name(args)?;
                let mut views = v.channel_views();
                let before = views.len();
                views.retain(|x| !x.name.eq_ignore_ascii_case(&name));
                if views.len() == before {
                    return Err(format!("no view {name:?}"));
                }
                v.set_channel_views(views)?;
                Ok(json!({ "deleted": name }))
            },
        )
        .needs_slide()
        .on_pane()
        .hidden()
        .describe("Delete a channel view from this slide."),
    );
}
