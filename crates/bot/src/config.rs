use std::fmt::Write as _;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::Context as _;
use serde::{Deserialize, Deserializer};

#[derive(Debug, thiserror::Error)]
#[error("Invalid theme")]
pub struct InvalidTheme;

impl FromStr for Theme {
	type Err = InvalidTheme;

	fn from_str(s: &str) -> Result<Self, Self::Err> {
		Ok(match s {
			"transparent" | "t" => Self::Transparent,
			"light" | "l" => Self::Light,
			"dark" | "d" => Self::Dark,
			_ => return Err(InvalidTheme),
		})
	}
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
	Transparent,
	Light,
	#[default]
	Dark,
}

impl<'de> Deserialize<'de> for Theme {
	fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
	where
		D: Deserializer<'de>,
	{
		let raw = String::deserialize(deserializer)?;
		raw.parse().map_err(|_| {
			serde::de::Error::custom(format!(
				"invalid theme {raw:?} (expected one of: dark/d, light/l, transparent/t)"
			))
		})
	}
}

impl Theme {
	pub const fn preamble(self) -> &'static str {
		match self {
			Self::Transparent => "",
			Self::Light => "#set page(fill: white)\n",
			Self::Dark => concat!(
				"#set page(fill: rgb(49, 51, 56))\n",
				"#set text(fill: rgb(219, 222, 225))\n",
			),
		}
	}
}

#[derive(Debug, thiserror::Error)]
#[error("Invalid page size")]
pub struct InvalidPageSize;

impl FromStr for PageSize {
	type Err = InvalidPageSize;

	fn from_str(s: &str) -> Result<Self, Self::Err> {
		Ok(match s {
			"preview" | "p" => Self::Preview,
			"auto" | "a" => Self::Auto,
			"default" | "d" => Self::Default,
			_ => return Err(InvalidPageSize),
		})
	}
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageSize {
	#[default]
	Preview,
	Auto,
	Default,
}

impl<'de> Deserialize<'de> for PageSize {
	fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
	where
		D: Deserializer<'de>,
	{
		let raw = String::deserialize(deserializer)?;
		raw.parse().map_err(|_| {
			serde::de::Error::custom(format!(
				"invalid page_size {raw:?} (expected one of: preview/p, auto/a, default/d)"
			))
		})
	}
}

impl PageSize {
	pub const fn preamble(self) -> &'static str {
		match self {
			Self::Preview => "#set page(width: 300pt, height: auto, margin: 10pt)\n",
			Self::Auto => "#set page(width: auto, height: auto, margin: 10pt)\n",
			Self::Default => "",
		}
	}
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
	pub page_size: PageSize,
	pub theme: Theme,
	pub preamble: String,
	pub fonts_dir: Option<PathBuf>,
}

impl Config {
	pub fn load() -> anyhow::Result<Self> {
		if let Some(path) = std::env::var_os("CONFIG_PATH") {
			let path = Path::new(&path);
			let contents = std::fs::read_to_string(path)
				.with_context(|| format!("failed to read config file {}", path.display()))?;
			return Self::from_toml(&contents)
				.with_context(|| format!("failed to parse config file {}", path.display()));
		}

		let default_path = Path::new("config.toml");
		if default_path.exists() {
			let contents = std::fs::read_to_string(default_path)
				.with_context(|| format!("failed to read config file {}", default_path.display()))?;
			return Self::from_toml(&contents)
				.with_context(|| format!("failed to parse config file {}", default_path.display()));
		}

		Ok(Self::default())
	}

	pub fn resolve_fonts_dir(&self) -> anyhow::Result<Option<PathBuf>> {
		if let Some(dir) = &self.fonts_dir {
			let metadata = std::fs::metadata(dir)
				.with_context(|| format!("failed to access configured fonts_dir {}", dir.display()))?;
			anyhow::ensure!(
				metadata.is_dir(),
				"configured fonts_dir {} is not a directory",
				dir.display()
			);
			return Ok(Some(dir.clone()));
		}

		let default_dir = Path::new("fonts");
		match std::fs::metadata(default_dir) {
			Ok(metadata) => {
				anyhow::ensure!(
					metadata.is_dir(),
					"default fonts directory {} is not a directory",
					default_dir.display()
				);
				Ok(Some(default_dir.to_path_buf()))
			}
			Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
			Err(error) => Err(error).with_context(|| {
				format!(
					"failed to access default fonts directory {}",
					default_dir.display()
				)
			}),
		}
	}

	fn from_toml(raw: &str) -> anyhow::Result<Self> {
		toml::from_str(raw).context("invalid TOML configuration")
	}
}

#[derive(Debug, Clone, Copy)]
pub struct Preamble<'a> {
	pub custom: &'a str,
	pub page_size: PageSize,
	pub theme: Theme,
}

impl Preamble<'_> {
	pub fn render(self) -> String {
		let page_size = self.page_size.preamble();
		let theme = self.theme.preamble();
		let custom = self.custom;

		if custom.is_empty() && page_size.is_empty() && theme.is_empty() {
			return String::new();
		}

		let mut out = String::from("// Begin preamble\n");
		if !custom.is_empty() {
			out.push_str("// Custom:\n");
			out.push_str(custom);
			if !custom.ends_with('\n') {
				out.push('\n');
			}
		}
		if !page_size.is_empty() {
			out.push_str("// Page size:\n");
			out.push_str(page_size);
		}
		if !theme.is_empty() {
			out.push_str("// Theme:\n");
			out.push_str(theme);
		}
		let _ = writeln!(out, "// End preamble");
		out
	}
}

#[cfg(test)]
mod tests {
	use std::path::PathBuf;
	use std::time::{SystemTime, UNIX_EPOCH};

	use super::{Config, PageSize, Preamble, Theme};

	fn temp_dir(prefix: &str) -> PathBuf {
		let nanos = SystemTime::now()
			.duration_since(UNIX_EPOCH)
			.unwrap()
			.as_nanos();
		let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
		std::fs::create_dir_all(&dir).unwrap();
		dir
	}

	#[test]
	fn default_config_from_empty_toml() {
		let config = Config::from_toml("").unwrap();
		assert_eq!(config.page_size, PageSize::Preview);
		assert_eq!(config.theme, Theme::Dark);
		assert_eq!(config.preamble, "");
		assert_eq!(config.fonts_dir, None);
	}

	#[test]
	fn parses_fonts_dir() {
		let config = Config::from_toml("fonts_dir = \"/custom/fonts\"").unwrap();
		assert_eq!(config.fonts_dir, Some(PathBuf::from("/custom/fonts")));
	}

	#[test]
	fn resolve_fonts_dir_accepts_existing_directory() {
		let dir = temp_dir("typst-bot-fonts-dir-ok");
		let config = Config {
			fonts_dir: Some(dir.clone()),
			..Config::default()
		};
		assert_eq!(config.resolve_fonts_dir().unwrap(), Some(dir.clone()));
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn resolve_fonts_dir_rejects_missing_explicit_directory() {
		let dir = std::env::temp_dir().join("typst-bot-fonts-dir-definitely-missing");
		let config = Config {
			fonts_dir: Some(dir),
			..Config::default()
		};
		assert!(config.resolve_fonts_dir().is_err());
	}

	#[test]
	fn resolve_fonts_dir_rejects_non_directory_path() {
		let dir = temp_dir("typst-bot-fonts-dir-file");
		let file = dir.join("not-a-dir");
		std::fs::write(&file, b"hello").unwrap();
		let config = Config {
			fonts_dir: Some(file),
			..Config::default()
		};
		assert!(config.resolve_fonts_dir().is_err());
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn parses_full_config_with_multiline_preamble() {
		let raw = r#"
page_size = "auto"
theme = "light"
preamble = '''
#set text(font: "New Computer Modern")
#show math.equation: set text(weight: "regular")
'''
"#;
		let config = Config::from_toml(raw).unwrap();
		assert_eq!(config.page_size, PageSize::Auto);
		assert_eq!(config.theme, Theme::Light);
		assert_eq!(
			config.preamble,
			"#set text(font: \"New Computer Modern\")\n#show math.equation: set text(weight: \"regular\")\n"
		);
	}

	#[test]
	fn parses_short_aliases() {
		let config = Config::from_toml("page_size = \"a\"\ntheme = \"t\"").unwrap();
		assert_eq!(config.page_size, PageSize::Auto);
		assert_eq!(config.theme, Theme::Transparent);
	}

	#[test]
	fn rejects_unknown_fields() {
		assert!(Config::from_toml("unknown_key = true").is_err());
	}

	#[test]
	fn rejects_invalid_values() {
		assert!(Config::from_toml("page_size = \"poster\"").is_err());
		assert!(Config::from_toml("theme = \"neon\"").is_err());
	}

	#[test]
	fn preamble_empty_when_all_sections_empty() {
		let preamble = Preamble {
			custom: "",
			page_size: PageSize::Default,
			theme: Theme::Transparent,
		};
		assert_eq!(preamble.render(), "");
	}

	#[test]
	fn preamble_orders_custom_before_page_size_and_theme() {
		let preamble = Preamble {
			custom: "#set text(font: \"New Computer Modern\")",
			page_size: PageSize::Auto,
			theme: Theme::Dark,
		};
		let rendered = preamble.render();
		let custom_pos = rendered.find("// Custom:").unwrap();
		let page_pos = rendered.find("// Page size:").unwrap();
		let theme_pos = rendered.find("// Theme:").unwrap();
		assert!(custom_pos < page_pos);
		assert!(page_pos < theme_pos);
		assert!(rendered.contains("#set text(font: \"New Computer Modern\")\n// Page size:\n"));
	}
}
