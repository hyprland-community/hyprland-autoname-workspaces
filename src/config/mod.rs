mod watcher;

pub use watcher::ConfigWatcher;

use indexmap::IndexMap;
use regex::Regex;
use semver::Version;
use serde::{Deserialize, Deserializer, Serialize};
use std::error::Error;
use std::fs;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::process;

const BIN_NAME: &str = env!("CARGO_BIN_NAME");

/// The release that last changed the config format, which is not the app version.
/// Files from an older release get the `--migrate-config` prompt.
///
/// Raise it, to the release that will ship the change, only when a file that works
/// today would stop working: a setting is renamed, removed or read differently.
/// `ConfigFileRaw::migrate` then has to convert the old settings.
/// A new optional setting needs no migration, so leave this alone.
const CONFIG_VERSION: &str = "1.1.0";

#[derive(Default, Clone, Debug)]
pub struct Config {
    pub config: ConfigFile,
    pub cfg_path: Option<PathBuf>,
}

fn default_delim_formatter() -> String {
    " ".to_string()
}

fn default_client_formatter() -> String {
    "{icon}".to_string()
}

fn default_client_active_formatter() -> String {
    "*{icon}*".to_string()
}

fn default_client_fullscreen_formatter() -> String {
    "[{icon}]".to_string()
}

fn default_client_dup_formatter() -> String {
    "{icon}{counter_sup}".to_string()
}

fn default_client_dup_fullscreen_formatter() -> String {
    "[{icon}]{delim}{icon}{counter_unfocused_sup}".to_string()
}

fn default_client_dup_active_formatter() -> String {
    "*{icon}*{delim}{icon}{counter_unfocused_sup}".to_string()
}

fn default_workspace_empty_formatter() -> String {
    "{id}".to_string()
}

fn default_workspace_formatter() -> String {
    "{id}:{delim}{clients}".to_string()
}

fn default_class() -> IndexMap<String, String> {
    IndexMap::from([("DEFAULT".to_string(), " {class}".to_string())])
}

// Nested serde default doesnt work.
impl Default for ConfigFormatRaw {
    fn default() -> Self {
        toml::from_str("").unwrap()
    }
}

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
pub struct ConfigFormatRaw {
    #[serde(default)]
    pub max_clients: Option<i32>,
    #[serde(default)]
    pub dedup: bool,
    #[serde(default)]
    pub dedup_inactive_fullscreen: bool,
    #[serde(default = "default_delim_formatter")]
    pub delim: String,
    #[serde(default = "default_workspace_formatter")]
    pub workspace: String,
    #[serde(default = "default_workspace_empty_formatter")]
    pub workspace_empty: String,
    #[serde(default = "default_client_formatter")]
    pub client: String,
    #[serde(default = "default_client_fullscreen_formatter")]
    pub client_fullscreen: String,
    #[serde(default = "default_client_active_formatter")]
    pub client_active: String,
    #[serde(default = "default_client_dup_formatter")]
    pub client_dup: String,
    #[serde(default = "default_client_dup_active_formatter")]
    pub client_dup_active: String,
    #[serde(default = "default_client_dup_fullscreen_formatter")]
    pub client_dup_fullscreen: String,
}

type TitleRules = IndexMap<String, IndexMap<String, String>>;

/// Reads the title rules of the 1.0 format. Anything else under these names is
/// ignored, as it always was, instead of making the whole config unreadable.
fn legacy_title_rules<'de, D: Deserializer<'de>>(deserializer: D) -> Result<TitleRules, D::Error> {
    let value = toml::Value::deserialize(deserializer)?;
    Ok(value.try_into().unwrap_or_default())
}

/// Adds the old rules after the current ones, which win when both have the same key.
fn merge_title_rules(rules: &mut TitleRules, old_rules: TitleRules) {
    for (class, titles) in old_rules {
        let current = rules.entry(class).or_default();
        for (title, icon) in titles {
            current.entry(title).or_insert(icon);
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct ConfigFileRaw {
    #[serde(default)]
    pub version: String,
    #[serde(default = "default_class", alias = "icons")]
    pub class: IndexMap<String, String>,
    #[serde(default, alias = "active_icons", alias = "icons_active")]
    pub class_active: IndexMap<String, String>,
    #[serde(default)]
    pub initial_class: IndexMap<String, String>,
    #[serde(default)]
    pub initial_class_active: IndexMap<String, String>,
    #[serde(default)]
    pub workspaces_name: IndexMap<String, String>,
    #[serde(default, alias = "title_icons")]
    pub title_in_class: IndexMap<String, IndexMap<String, String>>,
    #[serde(default, alias = "title_active_icons")]
    pub title_in_class_active: IndexMap<String, IndexMap<String, String>>,
    #[serde(default)]
    pub title_in_initial_class: IndexMap<String, IndexMap<String, String>>,
    #[serde(default)]
    pub title_in_initial_class_active: IndexMap<String, IndexMap<String, String>>,
    #[serde(default)]
    pub initial_title_in_class: IndexMap<String, IndexMap<String, String>>,
    #[serde(default)]
    pub initial_title_in_class_active: IndexMap<String, IndexMap<String, String>>,
    #[serde(default)]
    pub initial_title_in_initial_class: IndexMap<String, IndexMap<String, String>>,
    #[serde(default)]
    pub initial_title_in_initial_class_active: IndexMap<String, IndexMap<String, String>>,
    #[serde(default)]
    pub exclude: IndexMap<String, String>,
    #[serde(default)]
    pub format: ConfigFormatRaw,
    // Names from before 1.1.0. They have no effect until the config is migrated.
    #[serde(
        default,
        rename = "title",
        alias = "icons_title",
        deserialize_with = "legacy_title_rules",
        skip_serializing
    )]
    pub legacy_title: TitleRules,
    #[serde(
        default,
        rename = "title_active",
        deserialize_with = "legacy_title_rules",
        skip_serializing
    )]
    pub legacy_title_active: TitleRules,
}

#[derive(Default, Debug, Clone)]
pub struct ConfigFile {
    pub class: Vec<(Regex, String)>,
    pub class_active: Vec<(Regex, String)>,
    pub workspaces_name: Vec<(String, String)>,
    pub initial_class: Vec<(Regex, String)>,
    pub initial_class_active: Vec<(Regex, String)>,
    pub title_in_class: Vec<(Regex, Vec<(Regex, String)>)>,
    pub title_in_class_active: Vec<(Regex, Vec<(Regex, String)>)>,
    pub title_in_initial_class: Vec<(Regex, Vec<(Regex, String)>)>,
    pub title_in_initial_class_active: Vec<(Regex, Vec<(Regex, String)>)>,
    pub initial_title_in_class: Vec<(Regex, Vec<(Regex, String)>)>,
    pub initial_title_in_class_active: Vec<(Regex, Vec<(Regex, String)>)>,
    pub initial_title_in_initial_class: Vec<(Regex, Vec<(Regex, String)>)>,
    pub initial_title_in_initial_class_active: Vec<(Regex, Vec<(Regex, String)>)>,
    pub exclude: Vec<(Regex, Regex)>,
    pub format: ConfigFormatRaw,
}

impl Config {
    pub fn new(
        cfg_path: PathBuf,
        dump_config: bool,
        migrate_config: bool,
    ) -> Result<Config, Box<dyn Error>> {
        if !cfg_path.exists() {
            _ = create_default_config(&cfg_path);
        }

        Ok(Config {
            config: read_config_file(Some(cfg_path.clone()), dump_config, migrate_config)?,
            cfg_path: Some(cfg_path),
        })
    }
}

impl ConfigFileRaw {
    fn needs_migration(&self) -> Result<bool, Box<dyn Error>> {
        if !self.legacy_title.is_empty() || !self.legacy_title_active.is_empty() {
            return Ok(true);
        }
        // The version key came with the 1.1.0 names, so a file that has neither the
        // key nor the old names is read as a 1.1.0 one.
        let version = Version::parse(&self.version).unwrap_or(Version::new(1, 1, 0));
        Ok(version < Version::parse(CONFIG_VERSION)?)
    }

    pub fn migrate(&mut self, cfg_path: &Option<PathBuf>) -> Result<(), Box<dyn Error>> {
        merge_title_rules(
            &mut self.title_in_class,
            std::mem::take(&mut self.legacy_title),
        );
        merge_title_rules(
            &mut self.title_in_class_active,
            std::mem::take(&mut self.legacy_title_active),
        );
        self.version = CONFIG_VERSION.to_string();
        let config_updated = toml::to_string(&self)?;
        if let Some(path) = cfg_path {
            let config_file = &mut File::create(path)?;
            write!(config_file, "{config_updated}")?;
            println!("Config file successfully migrated in {path:?}");
        }
        Ok(())
    }
}

pub fn read_config_file(
    cfg_path: Option<PathBuf>,
    dump_config: bool,
    migrate_config: bool,
) -> Result<ConfigFile, Box<dyn Error>> {
    let mut config: ConfigFileRaw = match &cfg_path {
        Some(path) => {
            let config_string = fs::read_to_string(path)?;
            toml::from_str(&config_string).map_err(|e| format!("Unable to parse: {e:?}"))?
        }
        None => toml::from_str("").map_err(|e| format!("Unable to parse: {e:?}"))?,
    };

    migrate_config_file(&mut config, migrate_config, cfg_path)?;

    if dump_config {
        println!("{}", serde_json::to_string_pretty(&config)?);
        process::exit(0);
    }

    Ok(ConfigFile {
        class: generate_icon_config(&config.class),
        class_active: generate_icon_config(&config.class_active),
        workspaces_name: generate_workspaces_name_config(&config.workspaces_name),
        initial_class: generate_icon_config(&config.initial_class),
        initial_class_active: generate_icon_config(&config.initial_class_active),
        title_in_class: generate_title_config(&config.title_in_class),
        title_in_class_active: generate_title_config(&config.title_in_class_active),
        title_in_initial_class: generate_title_config(&config.title_in_initial_class),
        title_in_initial_class_active: generate_title_config(&config.title_in_initial_class_active),
        initial_title_in_class: generate_title_config(&config.initial_title_in_class),
        initial_title_in_class_active: generate_title_config(&config.initial_title_in_class_active),
        initial_title_in_initial_class: generate_title_config(
            &config.initial_title_in_initial_class,
        ),
        initial_title_in_initial_class_active: generate_title_config(
            &config.initial_title_in_initial_class_active,
        ),
        exclude: generate_exclude_config(&config.exclude),
        format: config.format,
    })
}

pub fn get_config_path(args: &Option<String>) -> Result<PathBuf, Box<dyn Error>> {
    let cfg_path = match args {
        Some(path) => PathBuf::from(path),
        _ => {
            let xdg_dirs = xdg::BaseDirectories::with_prefix(BIN_NAME)?;
            xdg_dirs.place_config_file("config.toml")?
        }
    };

    Ok(cfg_path)
}

fn migrate_config_file(
    config: &mut ConfigFileRaw,
    migrate_config: bool,
    cfg_path: Option<PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let Some(path) = &cfg_path else {
        return Ok(());
    };
    match (config.needs_migration()?, migrate_config) {
        (true, true) => config
            .migrate(&cfg_path)
            .map_err(|e| format!("Unable to migrate config {e:?}"))?,
        (true, false) => println!(
            "The config format has changed and {path:?} needs an update, run: {BIN_NAME} --migrate-config"
        ),
        (false, true) => println!("Config file {path:?} is up to date, nothing to migrate"),
        (false, false) => {}
    }
    Ok(())
}

pub fn create_default_config(cfg_path: &PathBuf) -> Result<String, Box<dyn Error + 'static>> {
    // TODO: maybe we should dump the config from the default values of the struct?
    let default_config = format!(
        r#"# Config format, not the app version. Only --migrate-config needs to change it.
version = "{CONFIG_VERSION}"

# [format]
# Deduplicate icons if enable.
# A superscripted counter will be added.
# dedup = false
# dedup_inactive_fullscreen = false # dedup more
# window delimiter
# delim = " "
# max_clients = 30 # you should not need this

# available formatter:
# {{counter_sup}} - superscripted count of clients on the workspace, and simple {{counter}}, {{delim}}
# {{icon}}, {{client}}
# workspace formatter
# workspace = "{{id}}:{{delim}}{{clients}}" # {{id}}, {{delim}} and {{clients}} are supported
# workspace_empty = "{{id}}" # {{id}}, {{delim}} and {{clients}} are supported
# client formatter
# client = "{{icon}}"
# client_active = "*{{icon}}*"

# deduplicate client formatter
# client_fullscreen = "[{{icon}}]"
# client_dup = "{{client}}{{counter_sup}}"
# client_dup_fullscreen = "[{{icon}}]{{delim}}{{icon}}{{counter_unfocused}}"

[class]
# Add your icons mapping
# use double quote the key and the value
# take class name from 'hyprctl clients'
"DEFAULT" = " {{class}}: {{title}}"
"(?i)Kitty" = "term"
"[Ff]irefox" = "browser"
"(?i)waydroid.*" = "droid"

[class_active]
DEFAULT = "*{{icon}}*"
"(?i)ExampleOneTerm" = "<span foreground='red'>{{icon}}</span>"

# [initial_class]
# "DEFAULT" = " {{class}}: {{title}}"
# "(?i)Kitty" = "term"

# [initial_class_active]
# "(?i)Kitty" = "*TERM*"

[title_in_class."(?i)kitty"]
"(?i)neomutt" = "neomutt"
# regex captures support is supported
# "emerge: (.+?/.+?)-.*" = "{{match1}}"

[title_in_class_active."(?i)firefox"]
"(?i)twitch" = "<span color='purple'>{{icon}}</span>"

# [title_in_initial_class."(?i)kitty"]
# "(?i)neomutt" = "neomutt"

# [initial_title_in_class."(?i)kitty"]
# "(?i)neomutt" = "neomutt"

# [initial_title_in_initial_class."(?i)kitty"]
# "(?i)neomutt" = "neomutt"

# [initial_title_in_class_active."(?i)kitty"]
# "zsh" = "*Zsh*"

# Add your applications that need to be exclude
# The key is the class, the value is the title.
# You can put an empty title to exclude based on
# class name only, "" make the job.
[exclude]
"" = "^$" # prevent displaying icon for windows with an empty title
"(?i)fcitx" = ".*" # will match all title for fcitx
"(?i)TestApp" = "" # will match all title for TestApp
aProgram = "^$" # will match null title for aProgram
"[Ss]team" = "^(Friends List.*)?$" # will match Steam friends list plus all popups (empty titles)

[workspaces_name]
0 = "zero"
1 = "one"
2 = "two"
3 = "three"
4 = "four"
5 = "five"
6 = "six"
7 = "seven"
8 = "eight"
9 = "nine"
10 = "ten"

"#
    );

    let mut config_file = File::create(cfg_path)?;
    write!(&mut config_file, "{}", default_config.trim())?;
    println!("Default config created in {cfg_path:?}");

    Ok(default_config.trim().to_string())
}
/// Creates a Regex from a given pattern and logs an error if the pattern is invalid.
///
/// # Arguments
///
/// * `pattern` - A string representing the regex pattern to be compiled.
///
/// # Returns
///
/// * `Option<Regex>` - Returns Some(Regex) if the pattern is valid, otherwise None.
///
/// # Example
///
/// ```
/// use regex::Regex;
/// use crate::regex_with_error_logging;
///
/// let valid_pattern = "Class1";
/// let invalid_pattern = "Class1[";
///
/// assert!(regex_with_error_logging(valid_pattern).is_some());
/// assert!(regex_with_error_logging(invalid_pattern).is_none());
/// ```
fn regex_with_error_logging(pattern: &str) -> Option<Regex> {
    match Regex::new(pattern) {
        Ok(re) => Some(re),
        Err(e) => {
            println!("Unable to parse regex: {e:?}");
            None
        }
    }
}

/// Generates the title configuration for the application.
///
/// This function accepts a nested IndexMap where the outer IndexMap's keys represent class names,
/// and the inner IndexMap's keys represent titles, and their values are icons.
/// It returns a Vec of tuples, where the first element is a Regex object created from the class name,
/// and the second element is a Vec of tuples containing a Regex object created from the title and the corresponding icon as a String.
///
/// # Arguments
///
/// * `icons` - A nested IndexMap where the outer keys are class names, and the inner keys are titles with their corresponding icon values.
///
/// # Examples
///
/// ```
/// let title_icons = generate_title_config(title_icons_map);
/// ```
fn generate_title_config(
    icons: &IndexMap<String, IndexMap<String, String>>,
) -> Vec<(Regex, Vec<(Regex, String)>)> {
    icons
        .iter()
        .filter_map(|(class, title_icon)| {
            regex_with_error_logging(class).map(|re| {
                (
                    re,
                    title_icon
                        .iter()
                        .filter_map(|(title, icon)| {
                            regex_with_error_logging(title).map(|re| (re, icon.to_string()))
                        })
                        .collect(),
                )
            })
        })
        .collect()
}

/// Generates the icon configuration for the application.
///
/// This function accepts an IndexMap where the keys represent class names and the values are icons.
/// It returns a Vec of tuples, where the first element is a Regex object created from the class name,
/// and the second element is the corresponding icon as a String.
/// Rules keep the order of the config file, except DEFAULT, which comes first.
///
/// # Arguments
///
/// * `icons` - An IndexMap with keys as class names and values as icons.
///
/// # Examples
///
/// ```
/// let icons_config = generate_icon_config(icons_map);
/// ```
fn generate_icon_config(icons: &IndexMap<String, String>) -> Vec<(Regex, String)> {
    let mut rules: Vec<_> = icons.iter().collect();
    // The default icon is looked up as a window whose class is "DEFAULT", so
    // a broad rule written above it must not match first.
    rules.sort_by_key(|(class, _)| *class != "DEFAULT");

    rules
        .into_iter()
        .filter_map(|(class, icon)| {
            regex_with_error_logging(class).map(|re| (re, icon.to_string()))
        })
        .collect()
}

/// Generates the exclude configuration for the application.
///
/// This function accepts an IndexMap where the keys represent class names and the values are titles.
/// It returns a Vec of tuples, where the first element is a Regex object created from the class name,
/// and the second element is a Regex object created from the title.
///
/// # Arguments
///
/// * `icons` - An IndexMap with keys as class names and values as titles.
///
/// # Examples
///
/// ```
/// let exclude_config = generate_exclude_config(exclude_map);
/// ```
fn generate_exclude_config(icons: &IndexMap<String, String>) -> Vec<(Regex, Regex)> {
    icons
        .iter()
        .filter_map(|(class, title)| {
            regex_with_error_logging(class).and_then(|re_class| {
                regex_with_error_logging(title).map(|re_title| (re_class, re_title))
            })
        })
        .collect()
}

/// Generates the workspaces id to name mapping
fn generate_workspaces_name_config(
    workspaces_name: &IndexMap<String, String>,
) -> Vec<(String, String)> {
    workspaces_name
        .iter()
        .filter_map(|(id, name)| {
            if id.parse::<i32>().is_ok() {
                Some((id.to_string(), name.to_string()))
            } else {
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_title_config() {
        let mut title_icons_map: IndexMap<String, IndexMap<String, String>> = IndexMap::new();
        let mut inner_map: IndexMap<String, String> = IndexMap::new();
        inner_map.insert("Title1".to_string(), "Icon1".to_string());
        title_icons_map.insert("Class1".to_string(), inner_map);

        let title_config = generate_title_config(&title_icons_map);

        assert_eq!(title_config.len(), 1);
        assert!(title_config[0].0.is_match("Class1"));
        assert_eq!(title_config[0].1.len(), 1);
        assert!(title_config[0].1[0].0.is_match("Title1"));
        assert_eq!(title_config[0].1[0].1, "Icon1");
    }

    #[test]
    fn test_generate_icon_config() {
        let mut list_class: IndexMap<String, String> = IndexMap::new();
        list_class.insert("Class1".to_string(), "Icon1".to_string());

        let icons_config = generate_icon_config(&list_class);

        assert_eq!(icons_config.len(), 1);
        assert!(icons_config[0].0.is_match("Class1"));
        assert_eq!(icons_config[0].1, "Icon1");
    }

    #[test]
    fn test_generate_exclude_config() {
        let mut list_exclude: IndexMap<String, String> = IndexMap::new();
        list_exclude.insert("Class1".to_string(), "Title1".to_string());

        let exclude_config = generate_exclude_config(&list_exclude);

        assert_eq!(exclude_config.len(), 1);
        assert!(exclude_config[0].0.is_match("Class1"));
        assert!(exclude_config[0].1.is_match("Title1"));
    }

    #[test]
    fn test_regex_with_error_logging() {
        let valid_pattern = "Class1";
        let invalid_pattern = "Class1[";

        assert!(regex_with_error_logging(valid_pattern).is_some());
        assert!(regex_with_error_logging(invalid_pattern).is_none());
    }

    #[test]
    fn test_config_new_and_read_again_then_compare_format() {
        let cfg_path = PathBuf::from("/tmp/hyprland-autoname-workspaces-test.toml");
        let config = Config::new(cfg_path.clone(), false, false);
        assert_eq!(config.is_ok(), true);
        let config = config.unwrap().clone();
        assert_eq!(config.cfg_path.clone(), Some(cfg_path.clone()));
        let format = config.config.format.clone();
        let config2 = read_config_file(Some(cfg_path.clone()), false, false).unwrap();
        let format2 = config2.format.clone();
        assert_eq!(format, format2);
    }

    const ORDERED_CONFIG: &str = r#"
[class]
"(?i)kitty-scratch" = "scratch"
"(?i)kitty.*" = "term"
"(?i)k.*" = "k"
"[A-Z].*" = "upper"
".*" = "any"
"DEFAULT" = "default"

[title_in_class."(?i)kitty"]
"(?i)neomutt inbox" = "inbox"
"(?i)neomutt" = "mail"
"(?i)n.*" = "n"
".*" = "title"

[title_in_class."(?i)kit.*"]
"(?i)neomutt" = "other mail"

[title_in_class.".*"]
"(?i)neomutt" = "any mail"

[exclude]
"(?i)fcitx" = ".*"
"(?i)f.*" = "^$"
"[Ss]team" = "^$"
"" = "^$"
"#;

    fn write_config(name: &str, content: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("{BIN_NAME}-{}-{name}", process::id()));
        fs::write(&path, content).unwrap();
        path
    }

    fn assert_rules_in_file_order(config: &ConfigFile) {
        let class: Vec<_> = config.class.iter().map(|(re, _)| re.as_str()).collect();
        // DEFAULT is the last rule in the file and the first one checked.
        assert_eq!(
            class,
            [
                "DEFAULT",
                "(?i)kitty-scratch",
                "(?i)kitty.*",
                "(?i)k.*",
                "[A-Z].*",
                ".*"
            ]
        );

        let title_class: Vec<_> = config
            .title_in_class
            .iter()
            .map(|(re, _)| re.as_str())
            .collect();
        assert_eq!(title_class, ["(?i)kitty", "(?i)kit.*", ".*"]);

        let titles: Vec<_> = config.title_in_class[0]
            .1
            .iter()
            .map(|(re, _)| re.as_str())
            .collect();
        assert_eq!(
            titles,
            ["(?i)neomutt inbox", "(?i)neomutt", "(?i)n.*", ".*"]
        );

        let exclude: Vec<_> = config.exclude.iter().map(|(re, _)| re.as_str()).collect();
        assert_eq!(exclude, ["(?i)fcitx", "(?i)f.*", "[Ss]team", ""]);
    }

    #[test]
    fn test_rules_keep_config_file_order() {
        let path = write_config("order.toml", ORDERED_CONFIG);
        let config = read_config_file(Some(path.clone()), false, false);
        fs::remove_file(path).unwrap();

        assert_rules_in_file_order(&config.unwrap());
    }

    /// Loads `content` from a file, returns the config and the file as it is afterwards.
    fn load(name: &str, content: &str, migrate: bool) -> (ConfigFile, String) {
        let path = write_config(name, content);
        let config = read_config_file(Some(path.clone()), false, migrate);
        let after = fs::read_to_string(&path).unwrap();
        fs::remove_file(path).unwrap();
        (config.unwrap(), after)
    }

    fn needs_migration(content: &str) -> bool {
        let config: ConfigFileRaw = toml::from_str(content).unwrap();
        config.needs_migration().unwrap()
    }

    fn title_rules(rules: &[(Regex, Vec<(Regex, String)>)]) -> Vec<(&str, Vec<(&str, &str)>)> {
        rules
            .iter()
            .map(|(class, titles)| {
                let titles = titles.iter().map(|(re, icon)| (re.as_str(), icon.as_str()));
                (class.as_str(), titles.collect())
            })
            .collect()
    }

    // As generated by 1.0.0, without the comments.
    const CONFIG_1_0: &str = r#"
[icons]
"DEFAULT" = "{class}: {title}"
"(?i)Kitty" = "term"

[icons_active]
DEFAULT = "*{icon}*"

[title."(?i)kitty"]
"(?i)neomutt" = "neomutt"

[title_active."(?i)firefox"]
"(?i)twitch" = "<span color='purple'>{icon}</span>"

[exclude]
"(?i)fcitx" = ".*"
"#;

    // Every setting of the format that CONFIG_VERSION names.
    const CURRENT_FORMAT: &str = r#"
version = "1.1.0"

[format]
dedup = true
dedup_inactive_fullscreen = true
delim = "1"
workspace = "2"
workspace_empty = "3"
client = "4"
client_fullscreen = "5"
client_active = "6"
client_dup = "7"
client_dup_active = "8"
client_dup_fullscreen = "9"

[class]
a = "1"
[class_active]
a = "2"
[initial_class]
a = "3"
[initial_class_active]
a = "4"
[workspaces_name]
1 = "5"
[title_in_class.a]
b = "6"
[title_in_class_active.a]
b = "7"
[title_in_initial_class.a]
b = "8"
[title_in_initial_class_active.a]
b = "9"
[initial_title_in_class.a]
b = "10"
[initial_title_in_class_active.a]
b = "11"
[initial_title_in_initial_class.a]
b = "12"
[initial_title_in_initial_class_active.a]
b = "13"
[exclude]
a = "14"
"#;

    #[test]
    fn test_config_format_matches_config_version() {
        let expected: toml::Table = toml::from_str(CURRENT_FORMAT).unwrap();
        let config: ConfigFileRaw = toml::from_str(CURRENT_FORMAT).unwrap();
        let actual: toml::Table = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();

        let help = "is no longer read under this name. If the config format changed, raise \
            CONFIG_VERSION, convert old files in ConfigFileRaw::migrate, then update this test";
        assert_eq!(config.version, CONFIG_VERSION, "update CURRENT_FORMAT too");
        for (key, value) in &expected {
            if key == "format" {
                for (key, value) in value.as_table().unwrap() {
                    assert_eq!(
                        actual["format"].get(key),
                        Some(value),
                        "format.{key} {help}"
                    );
                }
            } else {
                assert_eq!(actual.get(key), Some(value), "{key} {help}");
            }
        }
    }

    #[test]
    fn test_no_migration_when_format_did_not_change() {
        for version in ["1.1.0", "1.1.16", "1.2.1", "1.2.2", "99.0.0"] {
            let config = CURRENT_FORMAT.replace("1.1.0", version);
            assert!(!needs_migration(&config), "{version}");
        }
        // Without a version, only the names in use can tell.
        assert!(!needs_migration(ORDERED_CONFIG));
        assert!(!needs_migration(""));
        assert!(!needs_migration(include_str!("../../config.toml.example")));
    }

    #[test]
    fn test_default_config_needs_no_migration() {
        let path = write_config("default.toml", "");
        let default_config = create_default_config(&path);
        fs::remove_file(path).unwrap();

        assert!(!needs_migration(&default_config.unwrap()));
    }

    #[test]
    fn test_old_format_needs_migration() {
        assert!(needs_migration(CONFIG_1_0));
        assert!(needs_migration("version = \"1.0.0\""));
        // The README showed the old names until 1.2.2.
        assert!(needs_migration(
            "version = \"1.2.1\"\n[title.kitty]\nvim = \"v\""
        ));
        assert!(needs_migration(
            "version = \"1.2.1\"\n[title_active.kitty]\nvim = \"v\""
        ));
    }

    #[test]
    fn test_unknown_title_settings_are_still_ignored() {
        for config in ["title = \"My config\"", "[title]\nvim = \"v\""] {
            assert!(!needs_migration(config), "{config}");
        }
    }

    #[test]
    fn test_nothing_to_migrate_leaves_the_file_alone() {
        for config in [CURRENT_FORMAT, ORDERED_CONFIG] {
            let config = format!("# my comment\n{config}");
            assert_eq!(load("untouched.toml", &config, true).1, config);
        }
    }

    #[test]
    fn test_old_format_is_only_rewritten_on_request() {
        assert_eq!(load("prompt.toml", CONFIG_1_0, false).1, CONFIG_1_0);
    }

    #[test]
    fn test_migration_keeps_old_rules() {
        let (_, migrated) = load("old.toml", CONFIG_1_0, true);
        assert!(!needs_migration(&migrated));

        let (config, _) = load("old-again.toml", &migrated, false);
        assert_eq!(config.class[1].0.as_str(), "(?i)Kitty");
        assert_eq!(config.class_active[0].1, "*{icon}*");
        assert_eq!(config.exclude[0].0.as_str(), "(?i)fcitx");
        assert_eq!(
            title_rules(&config.title_in_class),
            [("(?i)kitty", vec![("(?i)neomutt", "neomutt")])]
        );
        assert_eq!(
            title_rules(&config.title_in_class_active),
            [(
                "(?i)firefox",
                vec![("(?i)twitch", "<span color='purple'>{icon}</span>")]
            )]
        );
    }

    #[test]
    fn test_migration_puts_old_title_rules_after_current_ones() {
        let content = r#"
[title.firefox]
youtube = "old yt"
google = "gg"

[title.kitty]
vim = "v"

[title_in_class.foot]
vim = "v"

[title_in_class.firefox]
youtube = "yt"
"#;
        let (config, _) = load("mixed.toml", content, true);
        assert_eq!(
            title_rules(&config.title_in_class),
            [
                ("foot", vec![("vim", "v")]),
                ("firefox", vec![("youtube", "yt"), ("google", "gg")]),
                ("kitty", vec![("vim", "v")]),
            ]
        );
    }

    #[test]
    fn test_migrated_config_keeps_rule_order() {
        let old_config = format!("version = \"1.0.0\"\n{ORDERED_CONFIG}");
        let (_, migrated) = load("migrate.toml", &old_config, true);
        let (config, _) = load("migrated.toml", &migrated, false);

        assert!(migrated.contains(&format!("version = \"{CONFIG_VERSION}\"")));
        assert_rules_in_file_order(&config);
    }
}
