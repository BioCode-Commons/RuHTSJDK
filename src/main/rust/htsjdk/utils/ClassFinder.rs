/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Package discovery from type declarations. The built-in catalog describes
//! the compiled port. A class path may also contain directories and JARs.
//! Only the headers of class files are needed. No bytecode is executed.
#![allow(non_snake_case)]
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    env,
    fs::{self, File},
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
};
use zip::ZipArchive;

/// A binary type name, class-file access flags and direct supertypes.
#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct ClassInfo {
    name: String,
    modifiers: u16,
    parents: Vec<String>,
}
impl ClassInfo {
    pub fn new(name: impl Into<String>, modifiers: u16, parents: Vec<String>) -> Self {
        Self {
            name: name.into(),
            modifiers,
            parents,
        }
    }
    pub fn getName(&self) -> &str {
        &self.name
    }
    pub fn getModifiers(&self) -> u16 {
        self.modifiers
    }
    pub fn parents(&self) -> &[String] {
        &self.parents
    }
}
impl AsRef<str> for ClassInfo {
    fn as_ref(&self) -> &str {
        self.getName()
    }
}

#[derive(Debug)]
pub struct ClassFinder {
    roots: Vec<PathBuf>,
    types: BTreeMap<String, ClassInfo>,
    native: BTreeSet<String>,
    classes: BTreeSet<ClassInfo>,
    jar: Option<PathBuf>,
}

impl Default for ClassFinder {
    fn default() -> Self {
        Self::new()
    }
}
impl ClassFinder {
    /// Discover native types and any additional class path selected by the caller.
    pub fn new() -> Self {
        let roots = env::var_os("CLASSPATH")
            .map(|p| env::split_paths(&p).collect::<Vec<_>>())
            .unwrap_or_else(|| vec![PathBuf::from(".")]);
        let mut this = Self::withClassPath(roots);
        for row in crate::HTSJDK_TYPE_CATALOG.lines() {
            let mut words = row.split_ascii_whitespace();
            let flags = words.next().unwrap().parse().unwrap();
            let name = words.next().unwrap();
            this.register(ClassInfo::new(
                name,
                flags,
                words.map(str::to_owned).collect(),
            ));
        }
        this
    }
    /// Like an explicit loader, this search uses only its own roots and registered types.
    pub fn withClassPath<I: IntoIterator<Item = impl Into<PathBuf>>>(roots: I) -> Self {
        Self {
            roots: roots
                .into_iter()
                .map(Into::into)
                .map(|p| {
                    if p.as_os_str().is_empty() {
                        PathBuf::from(".")
                    } else {
                        p
                    }
                })
                .collect(),
            types: BTreeMap::new(),
            native: BTreeSet::new(),
            classes: BTreeSet::new(),
            jar: None,
        }
    }
    /// The context can supply dependencies, but only the requested JAR contributes results.
    pub fn fromJar(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let canonical = match path.canonicalize() {
            Ok(p) => p,
            Err(e) if e.kind() == io::ErrorKind::NotFound => std::path::absolute(path)?,
            Err(e) => return Err(e),
        };
        let mut this = Self::new();
        this.roots.push(canonical.clone());
        this.jar = Some(canonical);
        Ok(this)
    }
    pub fn register(&mut self, info: ClassInfo) {
        self.native.insert(info.name.clone());
        self.types.entry(info.name.clone()).or_insert(info);
    }
    pub fn toClassName(&self, filename: &str) -> io::Result<String> {
        let (stem, _) = filename.rsplit_once(".class").ok_or_else(invalid)?;
        Ok(stem.replace(['/', '\\'], "."))
    }
    pub fn isConcrete(class: &ClassInfo) -> bool {
        // ACC_ABSTRACT and ACC_INTERFACE.
        class.modifiers & 0x0600 == 0
    }
    pub fn getClasses(&self) -> &BTreeSet<ClassInfo> {
        &self.classes
    }
    pub fn getClassesMut(&mut self) -> &mut BTreeSet<ClassInfo> {
        &mut self.classes
    }
    pub fn getConcreteClasses(&self) -> BTreeSet<ClassInfo> {
        self.classes
            .iter()
            .filter(|c| Self::isConcrete(c))
            .cloned()
            .collect()
    }
    /// Repeated searches accumulate matches. Broken entries and unreadable roots
    /// are ignored independently, as with a failed load in the original scanner.
    pub fn find(&mut self, packageName: &str, parentType: impl AsRef<str>) {
        let parent = parentType.as_ref();
        let package = packageName.replace('.', "/");
        if !safe_path(&package) {
            return;
        }
        let mut candidates = BTreeSet::new();
        if self.jar.is_none() {
            let dotted = package.replace('/', ".");
            let prefix = format!("{dotted}.");
            if self.native.iter().any(|n| n.starts_with(&prefix)) {
                candidates.extend(
                    self.native
                        .iter()
                        .filter(|n| n.starts_with(&dotted))
                        .cloned(),
                );
            }
        }
        let mut archives = Vec::new();
        for root in &self.roots {
            let selected = self.jar.as_ref().is_none_or(|jar| root == jar);
            if root.is_dir() {
                if selected {
                    scan_dir(root, &package, &mut candidates);
                }
            } else if let Ok(archive) = open_jar(root) {
                let dir = format!("{package}/");
                if selected && archive.index_for_name(&dir).is_some() {
                    candidates.extend(
                        archive
                            .file_names()
                            .filter_map(Result::ok)
                            .filter(|s| s.starts_with(&package) && s.ends_with(".class"))
                            .filter_map(|s| self.toClassName(&s).ok()),
                    );
                }
                archives.push(archive);
            }
        }
        for class in candidates {
            let mut stack = vec![class.clone()];
            let mut visited = HashSet::new();
            let mut matched = false;
            while let Some(name) = stack.pop() {
                if !visited.insert(name.clone()) {
                    continue;
                }
                if name != class && (name == parent || parent == "java.lang.Object") {
                    matched = true;
                    break;
                }
                if !self.types.contains_key(&name) {
                    let Some(info) = load(&name, &self.roots, &mut archives) else {
                        continue;
                    };
                    self.types.insert(name.clone(), info);
                }
                if name == parent || parent == "java.lang.Object" {
                    matched = true;
                    break;
                }
                stack.extend(self.types[&name].parents.iter().cloned());
            }
            if matched {
                self.classes.insert(self.types[&class].clone());
            }
        }
    }
}
fn safe_path(name: &str) -> bool {
    !name.contains(['\\', ':', '\0'])
        && !name.starts_with('/')
        && !name.split('/').any(|s| matches!(s, ".." | "."))
}
type Jar = ZipArchive<BufReader<File>>;
fn open_jar(path: &Path) -> io::Result<Jar> {
    ZipArchive::new(BufReader::new(File::open(path)?)).map_err(io::Error::other)
}
fn scan_dir(root: &Path, package: &str, classes: &mut BTreeSet<String>) {
    let mut pending = vec![root.join(package)];
    while let Some(path) = pending.pop() {
        let Ok(entries) = fs::read_dir(path) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ty) = entry.file_type() else {
                continue;
            };
            if ty.is_dir() {
                pending.push(entry.path());
            } else if ty.is_file() {
                if let Ok(path) = entry.path().strip_prefix(root) {
                    if let Some(name) = path.to_str().and_then(|s| s.strip_suffix(".class")) {
                        classes.insert(name.replace(['/', '\\'], "."));
                    }
                }
            }
        }
    }
}
fn load(name: &str, roots: &[PathBuf], archives: &mut [Jar]) -> Option<ClassInfo> {
    let path = format!("{}.class", name.replace('.', "/"));
    if !safe_path(&path) {
        return None;
    }
    for root in roots.iter().filter(|p| p.is_dir()) {
        if let Ok(file) = File::open(root.join(&path)) {
            return header(BufReader::new(file), name).ok();
        }
    }
    for archive in archives {
        if let Ok(file) = archive.by_name(&path) {
            return header(BufReader::new(file), name).ok();
        }
    }
    None
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid class declaration")
}
fn small(input: &mut impl Read) -> io::Result<u16> {
    let mut pair = [0; 2];
    input.read_exact(&mut pair)?;
    Ok(u16::from_be_bytes(pair))
}
/// Class and interface names use JVM modified UTF-8, including UTF-16 surrogate pairs.
fn binary_name(bytes: &[u8]) -> io::Result<String> {
    let mut units = Vec::new();
    let mut it = bytes.iter().copied();
    while let Some(b) = it.next() {
        let (mut unit, count) = match b {
            1..=127 => (b as u16, 0),
            192..=223 => ((b & 31) as u16, 1),
            224..=239 => ((b & 15) as u16, 2),
            _ => return Err(invalid()),
        };
        for _ in 0..count {
            let t = it.next().filter(|x| x & 0xc0 == 0x80).ok_or_else(invalid)?;
            unit = unit << 6 | u16::from(t & 63);
        }
        units.push(unit);
    }
    String::from_utf16(&units)
        .map(|x| x.replace('/', "."))
        .map_err(|_| invalid())
}
fn header(mut file: impl Read, expected: &str) -> io::Result<ClassInfo> {
    let mut prefix = [0; 8];
    file.read_exact(&mut prefix)?;
    if prefix[..4] != [0xca, 0xfe, 0xba, 0xbe] {
        return Err(invalid());
    }
    let count = usize::from(small(&mut file)?);
    let mut names = vec![None; count];
    let mut refs = vec![0; count];
    let mut index = 1;
    while index < count {
        let mut tag = [0];
        file.read_exact(&mut tag)?;
        match tag[0] {
            1 => {
                let len = small(&mut file)?;
                let mut raw = vec![0; usize::from(len)];
                file.read_exact(&mut raw)?;
                names[index] = Some(raw);
            }
            7 => refs[index] = small(&mut file)?,
            k => {
                let n = match k {
                    3 | 4 | 9..=12 | 17 | 18 => 4,
                    5 | 6 => {
                        index += 1;
                        8
                    }
                    8 | 16 | 19 | 20 => 2,
                    15 => 3,
                    _ => return Err(invalid()),
                };
                file.read_exact(&mut [0; 8][..n])?;
            }
        }
        index += 1;
    }
    let resolve = |i: u16| -> io::Result<String> {
        let index = refs.get(i as usize).ok_or_else(invalid)?;
        binary_name(
            names
                .get(*index as usize)
                .and_then(Option::as_deref)
                .ok_or_else(invalid)?,
        )
    };
    let modifiers = small(&mut file)?;
    let name = resolve(small(&mut file)?)?;
    if name != expected {
        return Err(invalid());
    }
    let parent = small(&mut file)?;
    let mut parents = Vec::new();
    if parent != 0 {
        parents.push(resolve(parent)?);
    }
    for _ in 0..small(&mut file)? {
        parents.push(resolve(small(&mut file)?)?);
    }
    Ok(ClassInfo::new(name, modifiers, parents))
}
