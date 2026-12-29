// Clean-room unit 10: names of java.io.File.createTempFile.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/temp_file_name.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 10.

use super::*;
use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
};
fn records(name: &str) -> impl Iterator<Item = String> {
    BufReader::new(fs::File::open(format!("../evidence/{name}.out")).unwrap())
        .lines()
        .map(Result::unwrap)
}
fn verify(kind: Type, p: &str, s: Option<&str>, d: Option<&Path>, answer: &str) {
    let want = answer.replace('@', "\0");
    let fields: Vec<_> = want.split('|').collect();
    let digits = fields[1]
        .split(|c: char| !c.is_ascii_digit())
        .max_by_key(|s| s.len())
        .unwrap_or("");
    let value = digits.parse().unwrap_or(12345);
    match create(kind, d, p, s, Some(value)) {
        Ok(f) => {
            assert_eq!(fields[0], "ok");
            assert_eq!(f.file_name().unwrap(), fields[1]);
            let md = f.metadata().unwrap();
            if fields.len() > 2 {
                assert_eq!(Path::new(fields[2]), f.parent().unwrap());
                let mut mode = String::new();
                for (i, c) in "rwxrwxrwx".chars().enumerate() {
                    mode.push(if md.permissions().mode() & (256 >> i) != 0 {
                        c
                    } else {
                        '-'
                    })
                }
                assert_eq!(mode, fields[3]);
                assert_eq!(md.is_dir().to_string(), fields[4]);
            }
            if kind == Type::Directory {
                fs::remove_dir(f).unwrap()
            } else {
                assert_eq!(md.len(), 0);
                fs::remove_file(f).unwrap()
            }
        }
        Err(e) => assert_eq!(format!("{}|{}", e.class, e.message), want),
    }
}
#[test]
#[ignore]
fn rules() {
    let root = std::env::temp_dir();
    let file = root.join("file");
    let deny = root.join("deny");
    fs::File::create_new(&file).unwrap();
    DirBuilder::new().mode(0o500).create(&deny).unwrap();
    let mut cases = 0;
    for line in records(&std::env::var("MASK_CASE").unwrap()) {
        let cols: Vec<_> = line.splitn(5, '|').collect();
        let t = [Type::Legacy, Type::File, Type::Directory][cols[0].parse::<usize>().unwrap()];
        if t == Type::Legacy && cols[1] == "<null>" {
            continue;
        }
        let p = if cols[1] == "<null>" {
            String::new()
        } else {
            cols[1].replace('@', "\0")
        };
        let s = cols[2].replace('@', "\0");
        verify(
            t,
            &p,
            if t == Type::Directory {
                Some("")
            } else if s == "<null>" {
                None
            } else {
                Some(&s)
            },
            (cols[3] != "-").then(|| Path::new(cols[3])),
            cols[4],
        );
        cases += 1;
    }
    fs::remove_file(file).unwrap();
    fs::remove_dir(deny).unwrap();
    println!("rules {cases}");
}
#[test]
#[ignore]
fn grid() {
    let mut it = records("grid");
    let mut n = 0;
    for kind in [Type::Legacy, Type::File, Type::Directory] {
        for i in 0..=300 {
            for j in 0..=if kind == Type::Directory { 0 } else { 300 } {
                verify(
                    kind,
                    &"P".repeat(i),
                    Some(&"S".repeat(j)),
                    None,
                    &it.next().unwrap(),
                );
                n += 1;
            }
        }
    }
    assert!(it.next().is_none());
    println!("grid {n}");
}
fn shape(s: &str, dir: bool) -> usize {
    let part = s.strip_prefix("pre").unwrap();
    let part = if dir {
        part
    } else {
        part.strip_suffix(".s").unwrap()
    };
    assert!(
        !part.starts_with('0')
            && part.len() >= 5
            && part.len() <= 20
            && part.parse::<u64>().is_ok()
    );
    part.len()
}
#[test]
#[ignore]
fn many() {
    let mut lengths = [0; 21];
    for (i, l) in records("names").enumerate() {
        lengths[shape(&l[3..], i % 3 == 2)] += 1
    }
    println!("java {lengths:?}");
    assert_eq!(lengths.iter().sum::<i32>(), 100000);
    let root = nio_create_temp_directory(None, Some("many")).unwrap();
    let start = std::time::Instant::now();
    std::thread::scope(|s| {
        for i in 0..32 {
            let d = &root;
            s.spawn(move || {
                for j in 0..3125 {
                    match (i * 3125 + j) % 3 {
                        0 => create_temp_file("pre", Some(".s"), Some(d)),
                        1 => nio_create_temp_file(Some(d), Some("pre"), Some(".s")),
                        _ => nio_create_temp_directory(Some(d), Some("pre")),
                    }
                    .unwrap();
                }
            });
        }
    });
    println!("32 threads mixed {:?}", start.elapsed());
    lengths.fill(0);
    for f in fs::read_dir(&root).unwrap() {
        let f = f.unwrap();
        lengths[shape(
            f.file_name().to_str().unwrap(),
            f.file_type().unwrap().is_dir(),
        )] += 1;
    }
    println!("rust {lengths:?}");
    assert_eq!(lengths.iter().sum::<i32>(), 100000);
    fs::remove_dir_all(root).unwrap();
    let root = nio_create_temp_directory(None, Some("files")).unwrap();
    let start = std::time::Instant::now();
    std::thread::scope(|s| {
        for _ in 0..32 {
            let d = &root;
            s.spawn(move || {
                for _ in 0..3125 {
                    create_temp_file("pre", Some(".s"), Some(d)).unwrap();
                }
            });
        }
    });
    println!("32 threads 100000 files {:?}", start.elapsed());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 100000);
    fs::remove_dir_all(root).unwrap();
    let root = nio_create_temp_directory(None, Some("speed")).unwrap();
    let start = std::time::Instant::now();
    for _ in 0..100000 {
        create_temp_file("pre", None, Some(&root)).unwrap();
    }
    println!("1 thread 100000 files {:?}", start.elapsed());
    fs::remove_dir_all(root).unwrap();
}
