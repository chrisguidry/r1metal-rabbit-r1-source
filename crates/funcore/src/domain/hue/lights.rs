// The bridge's rooms, zones, lights and scenes as CLIP v2 tells them (openhue-api's schemas), what the robot is told of them, and the request of a change.

use crate::base::json::{items, number_at, text_at, unescape, value_at};
use crate::base::math::round;
use crate::base::srgb;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

// The word a set_lights call names every light by, where no room, zone or light goes by it.
const ALL: &str = "all";
// The owner of the group of every light (CLIP v2 `bridge_home`).
const HOME_KIND: &str = "bridge_home";
// The bounds of a white's mirek a light takes (openhue-api `Mirek.yaml`), 6536 K to 2000 K.
const MIREK: core::ops::RangeInclusive<u32> = 153..=500;
// A white's mirek is a million over its kelvin.
const MIREK_KELVIN: u32 = 1_000_000;
const PERCENT: u8 = 100;
const CODE_TOP: f64 = 255.0;
const HEX_DIGITS: usize = 6;
const NOTHING: &str = "Nothing to change: give on, a brightness, a color, a white or a scene.";
const SCENE_ALONE: &str = "A scene sets the lights itself: recall it alone, or with a brightness.";
const COLOUR_OR_WHITE: &str = "Give a color or a white, not both.";
const NO_COLOUR: &str = "A color is #RRGGBB, and black is none: switch the lights off for it.";
const NO_LIGHTS: &str = "The bridge has no lights.";

// A kind of resource the errand reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Room,
    Zone,
    Light,
    // A room's, a zone's or the home's lights switched together.
    Group,
    Scene,
}

impl Kind {
    pub(super) const fn to_path(self) -> &'static str {
        match self {
            Kind::Room => "room",
            Kind::Zone => "zone",
            Kind::Light => "light",
            Kind::Group => "grouped_light",
            Kind::Scene => "scene",
        }
    }
}

/// What a set_lights call asks; each field left as it is none.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Change {
    pub(super) target: String,
    pub(super) is_on: Option<bool>,
    pub(super) brightness: Option<u8>,
    pub(super) colour: Option<String>,
    pub(super) kelvin: Option<u32>,
    pub(super) scene: Option<String>,
}

// A room or a zone: its devices or lights.
struct Place {
    id: String,
    name: String,
    members: Vec<String>,
}

struct Light {
    id: String,
    name: String,
    // The device it is part of, which a room holds.
    device: String,
    is_on: bool,
    brightness: Option<f64>,
    has_colour: bool,
    has_white: bool,
}

struct Group {
    id: String,
    owner: String,
    owner_kind: String,
    is_on: bool,
    brightness: Option<f64>,
}

struct Scene {
    id: String,
    name: String,
    // The room or zone it is of.
    group: String,
}

// What the bridge told of its resources.
#[derive(Default)]
pub(super) struct Home {
    rooms: Vec<Place>,
    zones: Vec<Place>,
    lights: Vec<Light>,
    groups: Vec<Group>,
    scenes: Vec<Scene>,
}

// What a change goes to.
enum Aim<'a> {
    Room(&'a Place),
    Zone(&'a Place),
    Light(&'a Light),
    All,
}

fn name_of(item: &str) -> Option<String> {
    text_at(item, &["metadata", "name"]).map(unescape)
}

fn ids(item: &str, list: &str) -> Vec<String> {
    items(item, &[list]).filter_map(|member| text_at(member, &["rid"])).map(String::from).collect()
}

fn write_state(text: &mut String, is_on: bool, brightness: Option<f64>) {
    match (is_on, brightness) {
        (true, Some(brightness)) => drop(write!(text, "on at {} %", round(brightness as f32))),
        (true, None) => text.push_str("on"),
        (false, _) => text.push_str("off"),
    }
}

// The CIE xy of an sRGB color written as #RRGGBB; none for what is no such color, and for black, which has none.
fn to_xy(colour: &str) -> Option<(f64, f64)> {
    let hex = colour.trim().trim_start_matches('#');
    if hex.len() != HEX_DIGITS || !hex.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let code = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok().map(|code| f64::from(code) / CODE_TOP);
    let light = [srgb::to_light(code(0)?), srgb::to_light(code(2)?), srgb::to_light(code(4)?)];
    let [x, y, z] = srgb::TO_XYZ.map(|row| row[0] * light[0] + row[1] * light[1] + row[2] * light[2]);
    let sum = x + y + z;
    (sum > 0.0).then(|| (x / sum, y / sum))
}

fn to_mirek(kelvin: u32) -> u32 {
    let mirek = (MIREK_KELVIN + kelvin / 2) / kelvin.max(1);
    mirek.clamp(*MIREK.start(), *MIREK.end())
}

impl Home {
    // Takes the data of an answer to a read of `kind`.
    pub(super) fn take(&mut self, kind: Kind, body: &str) {
        for item in items(body, &["data"]) {
            let id = || text_at(item, &["id"]).map(String::from);
            let is_on = number_at(item, &["on", "on"]).unwrap_or(false);
            let brightness = number_at(item, &["dimming", "brightness"]);
            match kind {
                Kind::Room | Kind::Zone => {
                    let (Some(id), Some(name)) = (id(), name_of(item)) else { continue };
                    let place = Place { id, name, members: ids(item, "children") };
                    if kind == Kind::Room { self.rooms.push(place) } else { self.zones.push(place) }
                }
                Kind::Light => {
                    let (Some(id), Some(name)) = (id(), name_of(item)) else { continue };
                    let device = text_at(item, &["owner", "rid"]).unwrap_or_default().into();
                    let (has_colour, has_white) =
                        (value_at(item, &["color"]).is_some(), value_at(item, &["color_temperature"]).is_some());
                    self.lights.push(Light { id, name, device, is_on, brightness, has_colour, has_white });
                }
                Kind::Group => {
                    let Some(id) = id() else { continue };
                    let owner = text_at(item, &["owner", "rid"]).unwrap_or_default().into();
                    let owner_kind = text_at(item, &["owner", "rtype"]).unwrap_or_default().into();
                    self.groups.push(Group { id, owner, owner_kind, is_on, brightness });
                }
                Kind::Scene => {
                    let (Some(id), Some(name)) = (id(), name_of(item)) else { continue };
                    let group = text_at(item, &["group", "rid"]).unwrap_or_default().into();
                    self.scenes.push(Scene { id, name, group });
                }
            }
        }
    }

    fn group_of(&self, owner: &str) -> Option<&Group> {
        self.groups.iter().find(|group| group.owner == owner)
    }

    fn home_group(&self) -> Option<&Group> {
        self.groups.iter().find(|group| group.owner_kind == HOME_KIND)
    }

    fn room_of(&self, light: &Light) -> Option<&Place> {
        self.rooms.iter().find(|room| room.members.iter().any(|member| *member == light.device || *member == light.id))
    }

    fn write_places(&self, text: &mut String, title: &str, places: &[Place]) {
        if places.is_empty() {
            return;
        }
        let _ = writeln!(text, "{title}:");
        for place in places {
            let _ = write!(text, "- {}: ", place.name);
            match self.group_of(&place.id) {
                Some(group) => write_state(text, group.is_on, group.brightness),
                None => text.push_str("no lights"),
            }
            let scenes: Vec<&str> =
                self.scenes.iter().filter(|scene| scene.group == place.id).map(|scene| scene.name.as_str()).collect();
            if !scenes.is_empty() {
                let _ = write!(text, "; scenes: {}", scenes.join(", "));
            }
            text.push('\n');
        }
    }

    // What the robot is told of the bridge: its rooms and zones with their scenes, its lights, and all of them together.
    pub(super) fn to_readout(&self) -> String {
        if self.lights.is_empty() {
            return NO_LIGHTS.into();
        }
        let mut text = String::new();
        self.write_places(&mut text, "Rooms", &self.rooms);
        self.write_places(&mut text, "Zones", &self.zones);
        text.push_str("Lights:\n");
        for light in &self.lights {
            let _ = write!(text, "- {}", light.name);
            if let Some(room) = self.room_of(light) {
                let _ = write!(text, ", in {}", room.name);
            }
            text.push_str(": ");
            write_state(&mut text, light.is_on, light.brightness);
            match (light.has_colour, light.has_white) {
                (true, true) => text.push_str(", takes colors and whites"),
                (true, false) => text.push_str(", takes colors"),
                (false, true) => text.push_str(", takes whites"),
                (false, false) => {}
            }
            text.push('\n');
        }
        if let Some(group) = self.home_group() {
            text.push_str("All lights: ");
            write_state(&mut text, group.is_on, group.brightness);
            text.push('\n');
        }
        text
    }

    fn find(&self, name: &str) -> Option<Aim<'_>> {
        let is_named = |named: &str| named.trim().eq_ignore_ascii_case(name.trim());
        let room = self.rooms.iter().find(|room| is_named(&room.name)).map(Aim::Room);
        let zone = || self.zones.iter().find(|zone| is_named(&zone.name)).map(Aim::Zone);
        let light = || self.lights.iter().find(|light| is_named(&light.name)).map(Aim::Light);
        room.or_else(zone).or_else(light).or_else(|| is_named(ALL).then_some(Aim::All))
    }

    fn to_names(&self) -> String {
        let places = self.rooms.iter().chain(&self.zones).map(|place| place.name.as_str());
        let names: Vec<&str> = places.chain(self.lights.iter().map(|light| light.name.as_str())).collect();
        names.join(", ")
    }

    // The scene of that name a change recalls, of the room or zone it goes to, or of any where it goes to all lights.
    fn find_scene(&self, aim: &Aim<'_>, name: &str) -> Result<&Scene, String> {
        let group = match aim {
            Aim::Room(place) | Aim::Zone(place) => Some(place.id.as_str()),
            Aim::All => None,
            Aim::Light(_) => return Err(String::from("A scene is a room's or a zone's: name the room or the zone.")),
        };
        let mut found = self
            .scenes
            .iter()
            .filter(|scene| group.is_none_or(|group| scene.group == group))
            .filter(|scene| scene.name.trim().eq_ignore_ascii_case(name.trim()));
        match (found.next(), found.next()) {
            (Some(scene), None) => Ok(scene),
            (Some(_), Some(_)) => Err(format!("Several rooms have a scene named {name}: name the room.")),
            (None, _) => Err(format!("No scene named {name} is there: read_lights names each.")),
        }
    }

    // The path under the resources and the body of the request a change makes, or why it makes none.
    pub(super) fn plan(&self, change: &Change) -> Result<(String, String), String> {
        let aim = self.find(&change.target).ok_or_else(|| {
            format!("No room, zone or light is named {}: they are {}.", change.target, self.to_names())
        })?;
        if let Some(name) = &change.scene {
            if change.is_on.is_some() || change.colour.is_some() || change.kelvin.is_some() {
                return Err(SCENE_ALONE.into());
            }
            let scene = self.find_scene(&aim, name)?;
            let dimming = match change.brightness.filter(|brightness| *brightness > 0) {
                Some(brightness) => format!(",\"dimming\":{{\"brightness\":{}}}", brightness.min(PERCENT)),
                None => String::new(),
            };
            return Ok((format!("scene/{}", scene.id), format!("{{\"recall\":{{\"action\":\"active\"{dimming}}}}}")));
        }
        if change.colour.is_some() && change.kelvin.is_some() {
            return Err(COLOUR_OR_WHITE.into());
        }
        let mut parts: Vec<String> = Vec::new();
        let brightness = change.brightness.map(|brightness| brightness.min(PERCENT));
        let is_lit =
            brightness.is_some_and(|brightness| brightness > 0) || change.colour.is_some() || change.kelvin.is_some();
        let is_on =
            change.is_on.or_else(|| (brightness == Some(0)).then_some(false)).or_else(|| is_lit.then_some(true));
        if let Some(is_on) = is_on {
            parts.push(format!("\"on\":{{\"on\":{is_on}}}"));
        }
        if let Some(brightness) = brightness.filter(|brightness| *brightness > 0) {
            parts.push(format!("\"dimming\":{{\"brightness\":{brightness}}}"));
        }
        if let Some(colour) = &change.colour {
            let (x, y) = to_xy(colour).ok_or(NO_COLOUR)?;
            parts.push(format!("\"color\":{{\"xy\":{{\"x\":{x:.4},\"y\":{y:.4}}}}}"));
        }
        if let Some(kelvin) = change.kelvin {
            parts.push(format!("\"color_temperature\":{{\"mirek\":{}}}", to_mirek(kelvin)));
        }
        if parts.is_empty() {
            return Err(NOTHING.into());
        }
        let path = match aim {
            Aim::Light(light) => format!("light/{}", light.id),
            Aim::Room(place) | Aim::Zone(place) => match self.group_of(&place.id) {
                Some(group) => format!("grouped_light/{}", group.id),
                None => return Err(format!("{} has no lights.", place.name)),
            },
            Aim::All => match self.home_group() {
                Some(group) => format!("grouped_light/{}", group.id),
                None => return Err(NO_LIGHTS.into()),
            },
        };
        Ok((path, format!("{{{}}}", parts.join(","))))
    }

    // The answer to a change the bridge made.
    pub(super) fn to_done(&self, change: &Change) -> String {
        let aim = match self.find(&change.target) {
            Some(Aim::Room(place)) => format!("the room {}", place.name),
            Some(Aim::Zone(place)) => format!("the zone {}", place.name),
            Some(Aim::Light(light)) => format!("the light {}", light.name),
            Some(Aim::All) | None => String::from("all lights"),
        };
        match &change.scene {
            Some(scene) => format!("Done: {aim} shows the scene {scene}."),
            None => format!("Done: {aim} is set."),
        }
    }
}

#[cfg(test)]
pub(super) mod samples {
    use super::Kind;

    // A bridge's answers to the reads of each kind, as CLIP v2 writes them, the fields the device reads among others.
    pub(in super::super) const ANSWERS: [(Kind, &str); 5] = [
        (
            Kind::Room,
            r#"{"errors":[],"data":[{"id":"r1","children":[{"rid":"d1","rtype":"device"}],"services":[{"rid":"g1","rtype":"grouped_light"}],"metadata":{"name":"Living room","archetype":"living_room"},"type":"room"}]}"#,
        ),
        (
            Kind::Zone,
            r#"{"errors":[],"data":[{"id":"z1","children":[{"rid":"l2","rtype":"light"}],"metadata":{"name":"Upstairs"},"type":"zone"}]}"#,
        ),
        (
            Kind::Light,
            r#"{"errors":[],"data":[{"id":"l1","owner":{"rid":"d1","rtype":"device"},"metadata":{"name":"Floor lamp"},"on":{"on":true},"dimming":{"brightness":39.6},"color":{"xy":{"x":0.3,"y":0.3}},"color_temperature":{"mirek":null},"type":"light"},{"id":"l2","owner":{"rid":"d2","rtype":"device"},"metadata":{"name":"Desk"},"on":{"on":false},"dimming":{"brightness":100.0},"color_temperature":{"mirek":366},"type":"light"}]}"#,
        ),
        (
            Kind::Group,
            r#"{"errors":[],"data":[{"id":"g1","owner":{"rid":"r1","rtype":"room"},"on":{"on":true},"dimming":{"brightness":39.6}},{"id":"g2","owner":{"rid":"z1","rtype":"zone"},"on":{"on":false}},{"id":"g0","owner":{"rid":"h1","rtype":"bridge_home"},"on":{"on":true}}]}"#,
        ),
        (
            Kind::Scene,
            r#"{"errors":[],"data":[{"id":"s1","metadata":{"name":"Relax"},"group":{"rid":"r1","rtype":"room"}},{"id":"s2","metadata":{"name":"Relax"},"group":{"rid":"z1","rtype":"zone"}}]}"#,
        ),
    ];
}

#[cfg(test)]
mod tests {
    use super::samples::ANSWERS;
    use super::*;

    fn home() -> Home {
        let mut home = Home::default();
        for (kind, body) in ANSWERS {
            home.take(kind, body);
        }
        home
    }

    fn change(target: &str) -> Change {
        Change { target: target.into(), ..Change::default() }
    }

    #[test]
    fn readout_lines() {
        assert_eq!(
            home().to_readout(),
            "Rooms:\n- Living room: on at 40 %; scenes: Relax\nZones:\n- Upstairs: off; scenes: Relax\nLights:\n- Floor lamp, in Living room: on at 40 %, takes colors and whites\n- Desk: off, takes whites\nAll lights: on\n",
            "each room with its group's state and its scenes, each light with its room and what it takes"
        );
        assert_eq!(Home::default().to_readout(), NO_LIGHTS);
    }

    #[test]
    fn changes_planned() {
        let home = home();
        let plan = |change: Change| home.plan(&change);
        assert_eq!(
            plan(Change { brightness: Some(40), ..change("living ROOM") }),
            Ok(("grouped_light/g1".into(), "{\"on\":{\"on\":true},\"dimming\":{\"brightness\":40}}".into())),
            "a room by its group, whatever the case of its name, a brightness switching it on"
        );
        assert_eq!(
            plan(Change { colour: Some("#FF0000".into()), ..change("Floor lamp") }),
            Ok(("light/l1".into(), "{\"on\":{\"on\":true},\"color\":{\"xy\":{\"x\":0.6401,\"y\":0.3300}}}".into())),
            "sRGB's red at its primary's xy"
        );
        for (kelvin, mirek) in [(2700, 370), (6500, 154), (10_000, 153), (1500, 500)] {
            assert_eq!(
                plan(Change { kelvin: Some(kelvin), ..change("Desk") }).map(|plan| plan.1),
                Ok(format!("{{\"on\":{{\"on\":true}},\"color_temperature\":{{\"mirek\":{mirek}}}}}")),
                "{kelvin} K as its mirek, within the bounds a light takes"
            );
        }
        assert_eq!(
            plan(Change { brightness: Some(0), ..change("all") }),
            Ok(("grouped_light/g0".into(), "{\"on\":{\"on\":false}}".into())),
            "every light by the home's group, a brightness of nought switching them off"
        );
        assert_eq!(
            plan(Change { scene: Some(" relax".into()), brightness: Some(60), ..change("Upstairs") }),
            Ok(("scene/s2".into(), "{\"recall\":{\"action\":\"active\",\"dimming\":{\"brightness\":60}}}".into())),
            "the zone's scene of that name, at a brightness"
        );
        let refused = [
            (
                change("Kitchen"),
                "No room, zone or light is named Kitchen: they are Living room, Upstairs, Floor lamp, Desk.",
            ),
            (change("Desk"), NOTHING),
            (
                Change { scene: Some("Relax".into()), ..change("all") },
                "Several rooms have a scene named Relax: name the room.",
            ),
            (Change { scene: Some("Relax".into()), is_on: Some(true), ..change("Upstairs") }, SCENE_ALONE),
            (
                Change { scene: Some("Relax".into()), ..change("Desk") },
                "A scene is a room's or a zone's: name the room or the zone.",
            ),
            (Change { colour: Some("#000000".into()), ..change("Desk") }, NO_COLOUR),
            (Change { colour: Some("orange".into()), ..change("Desk") }, NO_COLOUR),
            (Change { colour: Some("#FF8800".into()), kelvin: Some(3000), ..change("Desk") }, COLOUR_OR_WHITE),
        ];
        for (asked, answer) in refused {
            assert_eq!(plan(asked), Err(String::from(answer)));
        }
        assert_eq!(
            [
                home.to_done(&change("living room")),
                home.to_done(&Change { scene: Some("Relax".into()), ..change("Upstairs") })
            ],
            ["Done: the room Living room is set.", "Done: the zone Upstairs shows the scene Relax."]
        );
    }
}
