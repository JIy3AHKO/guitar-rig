//! Presets: files with the parameters of a plugin, and the menu to save and choose them.

use nih_plug::prelude::*;
use nih_plug_egui::egui::{menu, Button, Color32, Key, RichText, ScrollArea, TextEdit, Ui};
use serde_json::{Map, Value};
use std::path::PathBuf;
use std::{env, fs, io};

const BUTTON_WIDTH: f32 = 150.0;
const MENU_WIDTH: f32 = 200.0;

pub struct Presets {
    folder: PathBuf,
    fields: &'static [&'static str],
    /// Names and contents of those that come with the plugin.
    factory: &'static [(&'static str, &'static str)],
    /// The one that was chosen or saved last.
    current: String,
    /// What is typed as the name to save as.
    name: String,
    error: String,
}

impl Presets {
    /// `fields` are those `#[persist]` fields that belong to the sound.
    pub fn new(plugin: &str, fields: &'static [&'static str]) -> Self {
        let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
        let data = if cfg!(target_os = "macos") {
            home.join("Library/Application Support")
        } else {
            env::var_os("XDG_DATA_HOME").map_or(home.join(".local/share"), PathBuf::from)
        };
        let folder = data.join("pedanT").join(plugin.trim_start_matches("pedanT "));
        Self { folder, fields, factory: &[], current: String::new(), name: String::new(), error: String::new() }
    }

    pub fn with_factory(self, factory: &'static [(&'static str, &'static str)]) -> Self {
        Self { factory, ..self }
    }

    /// The button that opens the menu. Returns whether a preset was loaded.
    pub fn menu(&mut self, ui: &mut Ui, setter: &ParamSetter, params: &dyn Params) -> bool {
        let title = if self.current.is_empty() { "Presets" } else { &self.current };
        let button = Button::new(format!("{title} ⏷")).truncate();
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width().min(BUTTON_WIDTH));
            menu::menu_custom_button(ui, button, |ui| self.contents(ui, setter, params)).inner.unwrap_or(false)
        })
        .inner
    }

    fn contents(&mut self, ui: &mut Ui, setter: &ParamSetter, params: &dyn Params) -> bool {
        ui.set_width(MENU_WIDTH);
        let names = self.names();
        let mut done = None;
        ui.horizontal(|ui| {
            let field = TextEdit::singleline(&mut self.name).hint_text("Name").desired_width(120.0);
            let entered = ui.add(field).lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            // It becomes a file name.
            self.name.retain(|c| !c.is_control() && !"/\\:*?\"<>|".contains(c));
            let label = if names.contains(&self.name) { "Replace" } else { "Save" };
            let named = !self.name.trim().is_empty();
            if ui.add_enabled(named, Button::new(label)).clicked() || entered && named {
                self.name = self.name.trim().to_owned();
                done = Some((self.name.clone(), self.save(params).map(|()| false)));
            }
        });
        ui.separator();
        if ui.selectable_label(false, RichText::new("Default").italics()).clicked() {
            self.apply(setter, params, &Map::new());
            done = Some((String::new(), Ok(true)));
        }
        let room = ui.ctx().screen_rect().bottom() - ui.cursor().top() - 16.0;
        ScrollArea::vertical().max_height(room).show(ui, |ui| {
            for name in names {
                if ui.selectable_label(name == self.current, &name).clicked() {
                    let loaded = self.load(&name).map(|preset| self.apply(setter, params, &preset));
                    done = Some((name, loaded.map(|()| true)));
                }
            }
        });
        if !self.error.is_empty() {
            ui.label(RichText::new(&self.error).color(Color32::from_rgb(240, 110, 90)));
        }

        match done {
            Some((name, Ok(loaded))) => {
                self.current = name.clone();
                self.name = name;
                self.error.clear();
                ui.close_menu();
                loaded
            }
            Some((_, Err(error))) => {
                self.error = error.to_string();
                false
            }
            None => false,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.join(format!("{name}.json"))
    }

    fn names(&self) -> Vec<String> {
        let files = fs::read_dir(&self.folder).into_iter().flatten().flatten().map(|entry| entry.path());
        let mut names: Vec<String> = files
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .filter_map(|path| Some(path.file_stem()?.to_str()?.to_owned()))
            .chain(self.factory.iter().map(|(name, _)| (*name).to_owned()))
            .collect();
        names.sort_by_key(|name| (name.to_lowercase(), name.clone()));
        names.dedup();
        names
    }

    fn save(&self, params: &dyn Params) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        fs::write(self.path(&self.name), serde_json::to_string_pretty(&self.capture(params))?)
    }

    /// A file replaces the factory preset of the same name.
    fn load(&self, name: &str) -> io::Result<Map<String, Value>> {
        let factory = self.factory.iter().find(|(n, _)| *n == name).map(|(_, preset)| (*preset).to_owned());
        let preset = fs::read_to_string(self.path(name)).or_else(|error| factory.ok_or(error))?;
        Ok(serde_json::from_str(&preset)?)
    }

    /// Plain values by ID, so that ranges can change. The choices of an enum are saved by name.
    fn capture(&self, params: &dyn Params) -> Map<String, Value> {
        let values = sound_params(params).map(|(id, param)| {
            // SAFETY: `params` outlives the pointer.
            let value = unsafe {
                let normalized = param.unmodulated_normalized_value();
                match param {
                    ParamPtr::EnumParam(_) => param.normalized_value_to_string(normalized, false).into(),
                    ParamPtr::BoolParam(_) => (normalized > 0.5).into(),
                    _ => param.unmodulated_plain_value().into(),
                }
            };
            (id, value)
        });
        let fields = params.serialize_fields().into_iter().filter(|(key, _)| self.fields.contains(&key.as_str()));
        values.chain(fields.map(|(key, value)| (key, value.into()))).collect()
    }

    /// Turns the knobs. The state of the plugin isn't replaced as a whole, since that would
    /// interrupt the sound, and hang if the host isn't processing right now.
    /// What isn't in the preset gets its default value.
    fn apply(&self, setter: &ParamSetter, params: &dyn Params, preset: &Map<String, Value>) {
        for (id, param) in sound_params(params) {
            // SAFETY: `params` outlives the pointer.
            unsafe {
                let value = preset.get(&id).and_then(|value| match param {
                    ParamPtr::EnumParam(_) => param.string_to_normalized_value(value.as_str()?),
                    ParamPtr::BoolParam(_) => value.as_bool().map(|on| if on { 1.0 } else { 0.0 }),
                    _ => value.as_f64().map(|plain| param.preview_normalized(plain as f32)),
                });
                let value = value.unwrap_or(param.default_normalized_value());
                if (value - param.unmodulated_normalized_value()).abs() > 1e-6 {
                    setter.raw_context.raw_begin_set_parameter(param);
                    setter.raw_context.raw_set_parameter_normalized(param, value);
                    setter.raw_context.raw_end_set_parameter(param);
                }
            }
        }
        let field = |key: &&str| Some(((*key).to_owned(), preset.get(*key)?.as_str()?.to_owned()));
        params.deserialize_fields(&self.fields.iter().filter_map(field).collect());
    }
}

/// All but the bypass switch.
fn sound_params(params: &dyn Params) -> impl Iterator<Item = (String, ParamPtr)> {
    let map = params.param_map().into_iter().map(|(id, param, _)| (id, param));
    // SAFETY: only used while `params` is borrowed by the callers.
    map.filter(|(_, param)| unsafe { !param.flags().contains(ParamFlags::BYPASS) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Clone, Copy, Debug, Enum, PartialEq)]
    enum Shape {
        Sine,
        #[name = "Saw up"]
        Saw,
        Square,
    }

    #[derive(Params)]
    struct TestParams {
        #[id = "freq"]
        freq: FloatParam,
        #[id = "count"]
        count: IntParam,
        #[id = "sync"]
        sync: BoolParam,
        #[id = "shape"]
        shape: EnumParam<Shape>,
        #[id = "bypass"]
        bypass: BoolParam,
        #[persist = "sample"]
        sample: Mutex<String>,
        #[persist = "zoom"]
        zoom: Mutex<f32>,
    }

    impl TestParams {
        fn new(freq: f32, count: i32, on: bool, shape: Shape, text: &str) -> Self {
            let range = FloatRange::Skewed { min: 10.0, max: 20_000.0, factor: 0.3 };
            Self {
                freq: FloatParam::new("Freq", freq, range),
                count: IntParam::new("Count", count, IntRange::Linear { min: 1, max: 58 }),
                sync: BoolParam::new("Sync", on),
                shape: EnumParam::new("Shape", shape),
                bypass: BoolParam::new("Bypass", on).make_bypass(),
                sample: Mutex::new(text.to_owned()),
                zoom: Mutex::new(count as f32),
            }
        }
    }

    /// Notes what the parameters are set to, by name.
    #[derive(Default)]
    struct Host(Mutex<HashMap<String, f32>>);

    impl GuiContext for Host {
        fn plugin_api(&self) -> PluginApi {
            PluginApi::Clap
        }
        fn request_resize(&self) -> bool {
            true
        }
        unsafe fn raw_begin_set_parameter(&self, _: ParamPtr) {}
        unsafe fn raw_set_parameter_normalized(&self, param: ParamPtr, normalized: f32) {
            self.0.lock().unwrap().insert(param.name().to_owned(), param.preview_plain(normalized));
        }
        unsafe fn raw_end_set_parameter(&self, _: ParamPtr) {}
        fn get_state(&self) -> PluginState {
            unimplemented!()
        }
        fn set_state(&self, _: PluginState) {}
    }

    fn presets(folder: &str) -> Presets {
        let folder = env::temp_dir().join(format!("pedant-test-{}-{folder}", std::process::id()));
        Presets { folder, ..Presets::new("pedanT Test", &["sample"]) }
    }

    fn apply(presets: &Presets, params: &TestParams, preset: &Map<String, Value>) -> HashMap<String, f32> {
        let host = Host::default();
        presets.apply(&ParamSetter::new(&host), params, preset);
        host.0.into_inner().unwrap()
    }

    #[test]
    fn saved_presets_are_listed_and_bring_everything_back() {
        let mut presets = presets("files");
        assert!(presets.names().is_empty());
        let saved = TestParams::new(1234.5, 42, true, Shape::Saw, "/tmp/kick.wav");
        for name in ["b", "Ä – 1.5", "a"] {
            presets.name = name.to_owned();
            presets.save(&saved).unwrap();
        }
        assert_eq!(presets.names(), ["a", "b", "Ä – 1.5"]);

        let params = TestParams::new(100.0, 1, false, Shape::Sine, "");
        let changes = apply(&presets, &params, &presets.load("Ä – 1.5").unwrap());
        fs::remove_dir_all(&presets.folder).unwrap();
        assert!((changes["Freq"] - 1234.5).abs() < 0.1);
        assert_eq!((changes["Count"], changes["Sync"], changes["Shape"]), (42.0, 1.0, 1.0));
        // Neither the bypass switch nor how the window looks.
        assert_eq!(changes.len(), 4);
        assert_eq!((params.sample.lock().unwrap().as_str(), *params.zoom.lock().unwrap()), ("/tmp/kick.wav", 1.0));
    }

    #[test]
    fn a_file_replaces_the_factory_preset_of_its_name() {
        let mut presets = presets("factory").with_factory(&[("b", r#"{ "count": 7 }"#), ("a", "{}")]);
        assert_eq!(presets.names(), ["a", "b"]);
        assert_eq!(presets.load("b").unwrap()["count"], 7);
        presets.name = "b".to_owned();
        presets.save(&TestParams::new(100.0, 42, false, Shape::Sine, "")).unwrap();
        let loaded = (presets.names(), presets.load("b").unwrap()["count"].clone());
        fs::remove_dir_all(&presets.folder).unwrap();
        assert_eq!(loaded, (vec!["a".to_owned(), "b".to_owned()], 42.0.into()));
    }

    #[test]
    fn only_touches_what_differs() {
        let params = TestParams::new(1234.5, 42, true, Shape::Square, "x");
        let presets = presets("same");
        assert!(apply(&presets, &params, &presets.capture(&params)).is_empty());
        assert!(apply(&presets, &params, &Map::new()).is_empty(), "these are the defaults");
        assert_eq!(*params.sample.lock().unwrap(), "x");
    }

    #[test]
    fn survives_presets_of_other_versions() {
        let params = TestParams::new(100.0, 5, false, Shape::Sine, "");
        let preset = r#"{ "count": 1000, "shape": "Removed", "freq": "text", "gone": 1 }"#;
        let changes = apply(&presets("versions"), &params, &serde_json::from_str(preset).unwrap());
        assert_eq!(changes, HashMap::from([("Count".to_owned(), 58.0)]));
        assert!(presets("missing").load("nothing").is_err());
    }
}
