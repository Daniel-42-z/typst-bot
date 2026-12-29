use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use typst::diag::{eco_format, FileError, FileResult, PackageError, PackageResult};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::package::PackageSpec;
use typst::syntax::{FileId, Source, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt as _};

struct FileEntry {
	bytes: Bytes,
	/// This field is filled on demand.
	source: Option<Source>,
}

impl FileEntry {
	fn source(&mut self, id: FileId) -> FileResult<Source> {
		// Fallible `get_or_insert`.
		let source = if let Some(source) = &self.source {
			source
		} else {
			let contents = std::str::from_utf8(&self.bytes).map_err(|_| FileError::InvalidUtf8)?;
			// Defuse the BOM!
			let contents = contents.trim_start_matches('\u{feff}');
			let source = Source::new(id, contents.into());
			self.source.insert(source)
		};
		Ok(source.clone())
	}
}

pub struct Sandbox {
	library: LazyHash<Library>,
	book: LazyHash<FontBook>,
	fonts: Vec<Font>,

	cache_directory: PathBuf,
	http: ureq::Agent,
	files: Mutex<HashMap<FileId, FileEntry>>,
}

fn is_font_file(path: &Path) -> bool {
	path.extension()
		.and_then(|ext| ext.to_str())
		.is_some_and(|ext| {
			ext.eq_ignore_ascii_case("ttf")
				|| ext.eq_ignore_ascii_case("otf")
				|| ext.eq_ignore_ascii_case("ttc")
				|| ext.eq_ignore_ascii_case("otc")
		})
}

fn collect_font_files_recursive(
	dir: &Path,
	visited: &mut HashSet<PathBuf>,
	out: &mut Vec<PathBuf>,
) {
	let canonical = match std::fs::canonicalize(dir) {
		Ok(path) => path,
		Err(error) => {
			eprintln!(
				"warning: skipping unreadable fonts directory {}: {error}",
				dir.display()
			);
			return;
		}
	};
	if !visited.insert(canonical) {
		return;
	}

	let read_dir = match std::fs::read_dir(dir) {
		Ok(entries) => entries,
		Err(error) => {
			eprintln!(
				"warning: skipping unreadable fonts directory {}: {error}",
				dir.display()
			);
			return;
		}
	};

	let mut paths = Vec::new();
	for entry in read_dir {
		match entry {
			Ok(entry) => paths.push(entry.path()),
			Err(error) => {
				eprintln!(
					"warning: failed to read entry in fonts directory {}: {error}",
					dir.display()
				);
			}
		}
	}
	paths.sort();

	for path in paths {
		let metadata = match std::fs::metadata(&path) {
			Ok(meta) => meta,
			Err(error) => {
				eprintln!(
					"warning: skipping inaccessible font path {}: {error}",
					path.display()
				);
				continue;
			}
		};

		if metadata.is_dir() {
			collect_font_files_recursive(&path, visited, out);
		} else if metadata.is_file() && is_font_file(&path) {
			out.push(path);
		}
	}
}

fn collect_font_files(root: &Path) -> Vec<PathBuf> {
	let mut visited = HashSet::new();
	let mut files = Vec::new();
	collect_font_files_recursive(root, &mut visited, &mut files);
	files
}

fn load_custom_fonts(dir: &Path) -> Vec<Font> {
	let mut loaded = Vec::new();
	for path in collect_font_files(dir) {
		let bytes = match std::fs::read(&path) {
			Ok(bytes) => bytes,
			Err(error) => {
				eprintln!(
					"warning: failed to read font file {}: {error}",
					path.display()
				);
				continue;
			}
		};
		let buffer = Bytes::new(bytes);
		let face_count = ttf_parser::fonts_in_collection(&buffer).unwrap_or(1);
		for face in 0..face_count {
			if let Some(font) = Font::new(buffer.clone(), face) {
				loaded.push(font);
			} else {
				eprintln!(
					"warning: failed to parse font face {face} in {}",
					path.display()
				);
			}
		}
	}
	eprintln!(
		"loaded {} custom font face(s) from {}",
		loaded.len(),
		dir.display()
	);
	loaded
}

fn fonts(fonts_dir: Option<&Path>) -> Vec<Font> {
	let mut loaded = fonts_dir.map_or_else(Vec::new, load_custom_fonts);
	loaded.extend(
		typst_assets::fonts()
			.chain(typst_dev_assets::fonts())
			.flat_map(|bytes| {
				let buffer = Bytes::new(bytes);
				let face_count = ttf_parser::fonts_in_collection(&buffer).unwrap_or(1);
				(0..face_count).map(move |face| {
					Font::new(buffer.clone(), face).expect("failed to load font from typst-assets")
				})
			}),
	);
	loaded
}

fn make_source(source: String) -> Source {
	Source::detached(source)
}

fn get_time() -> time::OffsetDateTime {
	time::OffsetDateTime::now_utc()
}

fn retry<T, E>(mut f: impl FnMut() -> Result<T, E>) -> Result<T, E> {
	if let Ok(ok) = f() {
		Ok(ok)
	} else {
		f()
	}
}

pub struct WithSource<'a> {
	sandbox: &'a Sandbox,
	source: Source,
	time: time::OffsetDateTime,
}

impl Sandbox {
	pub fn new() -> Self {
		let fonts_dir = std::env::var_os("TYPST_BOT_FONTS_DIR").map(PathBuf::from);
		let fonts = fonts(fonts_dir.as_deref());

		Self {
			library: LazyHash::new(Library::default()),
			book: LazyHash::new(FontBook::from_fonts(&fonts)),
			fonts,

			cache_directory: std::env::var_os("CACHE_DIRECTORY")
				.expect("need the `CACHE_DIRECTORY` env var")
				.into(),
			http: ureq::agent(),
			files: Mutex::new(HashMap::new()),
		}
	}

	pub fn with_source(&self, source: String) -> WithSource<'_> {
		WithSource {
			sandbox: self,
			source: make_source(source),
			time: get_time(),
		}
	}

	/// Returns the system path of the unpacked package.
	fn ensure_package(&self, package: &PackageSpec) -> PackageResult<PathBuf> {
		let package_subdir = format!("{}/{}/{}", package.namespace, package.name, package.version);
		let path = self.cache_directory.join(package_subdir);

		if path.exists() {
			return Ok(path);
		}

		eprintln!("downloading {package}");
		crate::write_progress(format!("downloading {package}"));

		let url = format!(
			"https://packages.typst.org/{}/{}-{}.tar.gz",
			package.namespace, package.name, package.version,
		);

		let response = retry(|| {
			let response = self
				.http
				.get(&url)
				.call()
				.map_err(|error| eco_format!("{error}"))?;

			let status = response.status();
			if !status.is_success() {
				return Err(eco_format!(
					"response returned unsuccessful status code {status}",
				));
			}

			Ok(response)
		})
		.map_err(|error| PackageError::NetworkFailed(Some(error)))?;

		let compressed_archive = response
			.into_body()
			.read_to_vec()
			.map_err(|error| PackageError::NetworkFailed(Some(eco_format!("{error}"))))?;
		let raw_archive = zune_inflate::DeflateDecoder::new(&compressed_archive)
			.decode_gzip()
			.map_err(|error| PackageError::MalformedArchive(Some(eco_format!("{error}"))))?;
		let mut archive = tar::Archive::new(raw_archive.as_slice());
		archive.unpack(&path).map_err(|error| {
			_ = std::fs::remove_dir_all(&path);
			PackageError::MalformedArchive(Some(eco_format!("{error}")))
		})?;

		Ok(path)
	}

	// Weird pattern because mapping a MutexGuard is not stable yet.
	fn file<T>(&self, id: FileId, map: impl FnOnce(&mut FileEntry) -> T) -> FileResult<T> {
		let mut files = self.files.lock().unwrap();
		if let Some(entry) = files.get_mut(&id) {
			return Ok(map(entry));
		}
		// `files` must stay locked here so we don't download the same package multiple times.
		// TODO proper multithreading, maybe with typst-kit.

		if let VirtualRoot::Package(package) = id.root() {
			let package_dir = self.ensure_package(package)?;
			let path = id.vpath().realize(&package_dir)?;
			let contents = std::fs::read(&path).map_err(|error| FileError::from_io(error, &path))?;
			let entry = files.entry(id).or_insert(FileEntry {
				bytes: Bytes::new(contents),
				source: None,
			});
			return Ok(map(entry));
		}

		Err(FileError::NotFound(id.vpath().get_without_slash().into()))
	}
}

impl WithSource<'_> {
	pub fn main_source(&self) -> &Source {
		&self.source
	}
}

impl typst::World for WithSource<'_> {
	fn library(&self) -> &LazyHash<Library> {
		&self.sandbox.library
	}

	fn main(&self) -> FileId {
		self.source.id()
	}

	fn source(&self, id: FileId) -> FileResult<Source> {
		if id == self.source.id() {
			Ok(self.source.clone())
		} else {
			self.sandbox.file(id, |file| file.source(id))?
		}
	}

	fn book(&self) -> &LazyHash<FontBook> {
		&self.sandbox.book
	}

	fn font(&self, id: usize) -> Option<Font> {
		self.sandbox.fonts.get(id).cloned()
	}

	fn file(&self, id: FileId) -> FileResult<Bytes> {
		self.sandbox.file(id, |file| file.bytes.clone())
	}

	fn today(&self, offset: Option<Duration>) -> Option<Datetime> {
		// We are in UTC.
		const DEFAULT_OFFSET: i32 = 0;
		let offset = offset.map_or(DEFAULT_OFFSET, |dur| dur.seconds().trunc() as i32);
		let offset = time::UtcOffset::from_whole_seconds(offset).ok()?;
		let time = self.time.checked_to_offset(offset)?;
		Some(Datetime::Date(time.date()))
	}
}

#[cfg(test)]
mod tests {
	use std::path::{Path, PathBuf};
	use std::time::{SystemTime, UNIX_EPOCH};

	use super::{collect_font_files, fonts, is_font_file, load_custom_fonts};
	use typst::text::FontBook;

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
	fn filters_supported_font_extensions_case_insensitively() {
		for name in ["a.ttf", "b.OTF", "c.ttc", "d.OTC", "sub/e.Ttf"] {
			assert!(is_font_file(Path::new(name)), "{name} should be accepted");
		}
		for name in ["a.txt", "b.woff2", "c.png", "no_ext", "ttf"] {
			assert!(!is_font_file(Path::new(name)), "{name} should be rejected");
		}
	}

	#[cfg(unix)]
	#[test]
	fn collects_recursively_follows_symlinks_and_handles_cycles() {
		let root = temp_dir("typst-bot-font-collect");
		let sub = root.join("sub");
		let external = temp_dir("typst-bot-font-external");
		std::fs::create_dir_all(&sub).unwrap();

		std::fs::write(root.join("a.ttf"), b"").unwrap();
		std::fs::write(root.join("ignore.txt"), b"").unwrap();
		std::fs::write(sub.join("b.otf"), b"").unwrap();
		std::fs::write(external.join("c.ttc"), b"").unwrap();

		std::os::unix::fs::symlink(&external, root.join("linked_dir")).unwrap();
		std::os::unix::fs::symlink(&root, sub.join("cycle")).unwrap();

		let files = collect_font_files(&root);
		let names: Vec<_> = files
			.iter()
			.filter_map(|p| p.file_name().and_then(|n| n.to_str()))
			.collect();
		assert_eq!(names, vec!["a.ttf", "c.ttc", "b.otf"]);

		let _ = std::fs::remove_dir_all(&root);
		let _ = std::fs::remove_dir_all(&external);
	}

	#[test]
	fn loads_valid_custom_fonts_and_skips_corrupt_files() {
		let root = temp_dir("typst-bot-font-load");
		let sample_bytes = typst_assets::fonts().next().unwrap();
		std::fs::write(root.join("valid.otf"), sample_bytes).unwrap();
		std::fs::write(root.join("corrupt.ttf"), b"not a valid font").unwrap();
		std::fs::write(root.join("readme.txt"), b"ignore me").unwrap();

		let loaded = load_custom_fonts(&root);
		assert!(!loaded.is_empty());

		let all_fonts = fonts(Some(&root));
		let book = FontBook::from_fonts(&all_fonts);
		let family = loaded[0].info().family.to_lowercase();
		let variant = loaded[0].info().variant;
		let selected = book.select(&family, variant).unwrap();
		assert!(selected < loaded.len());

		let _ = std::fs::remove_dir_all(&root);
	}
}
