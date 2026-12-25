use crate::*;
use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};

const PASSWORD: &str = "gizli-Parola-71";
const USER: &str = "ayse-kullanici-71";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("fang-vault-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn bin(&self) -> PathBuf {
        self.0.join("vault.bin")
    }

    fn save(&self, site: &str, user: &str, password: &str) -> Id {
        let site = Site::parse(site).unwrap();
        change(&self.0, |vault| {
            vault.save_login(&site, user, &password.into(), 5)
        })
        .unwrap()
    }

    fn password(&self, id: Id) -> Result<String> {
        read(&self.0, |vault| {
            Ok(vault.login_secret(id)?.password.show().to_owned())
        })
    }

    fn logins(&self) -> Vec<Login> {
        read(&self.0, |vault| Ok(vault.logins())).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn site(text: &str) -> Site {
    Site::parse(text).unwrap()
}

#[test]
fn nothing_is_written_before_it_is_needed() {
    let dir = TempDir::new();
    assert!(dir.logins().is_empty());
    change(&dir.0, |vault| {
        vault.remove(7);
        Ok(())
    })
    .unwrap();
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn passwords_come_back_and_are_not_in_the_files() {
    let dir = TempDir::new();
    let id = dir.save("https://magaza-71.example/giris?x=1", USER, PASSWORD);
    assert_eq!(dir.password(id).unwrap(), PASSWORD);
    let login = dir.logins().remove(0);
    assert_eq!(login.site.to_string(), "https://magaza-71.example");
    assert_eq!((login.user.as_str(), login.created), (USER, 5));
    let mut names = Vec::new();
    for file in fs::read_dir(&dir.0).unwrap() {
        let path = file.unwrap().path();
        let bytes = fs::read(&path).unwrap();
        for word in [PASSWORD, USER, "magaza-71"] {
            let wide: Vec<u8> = word.encode_utf16().flat_map(u16::to_le_bytes).collect();
            for word in [word.as_bytes(), &wide] {
                assert!(!bytes.windows(word.len()).any(|part| part == word));
            }
        }
        names.push(path.file_name().unwrap().to_owned());
    }
    names.sort();
    assert_eq!(names, ["vault.bin", "vault.key"]);
}

#[test]
fn nothing_secret_is_in_debug_or_errors() {
    let dir = TempDir::new();
    let id = dir.save("https://magaza-71.example", USER, PASSWORD);
    let shown = read(&dir.0, |vault| {
        let page = site("https://magaza-71.example");
        let (fitting, secret) = (vault.fitting(&page), vault.login_secret(id)?);
        let judged = vault.judge(&page, USER, &"x".into(), &Secret::default())?;
        let wrong = vault.password_for(id, &site("https://a.example"), true);
        let wrong = wrong.unwrap_err();
        Ok(format!("{fitting:?}{secret:?}{judged:?}{wrong:?}{wrong}"))
    })
    .unwrap();
    for word in [PASSWORD, USER, "magaza"] {
        assert!(!shown.contains(word), "{shown}");
    }
}

#[test]
fn every_writing_uses_new_nonces() {
    let dir = TempDir::new();
    let id = dir.save("https://a.example", USER, PASSWORD);
    let first = file::load(&dir.0).unwrap().unwrap().records.remove(0);
    let page = site("https://a.example");
    change(&dir.0, |vault| {
        vault.edit_login(id, USER, &PASSWORD.into(), 5)
    })
    .unwrap();
    let second = file::load(&dir.0).unwrap().unwrap().records.remove(0);
    assert_ne!(first.about.0[..12], second.about.0[..12]);
    assert_ne!(first.secret.0[..12], second.secret.0[..12]);
    // The length of a password cannot be seen.
    let other = dir.save("https://a.example", "x", "1");
    assert_ne!(other, id);
    let records = file::load(&dir.0).unwrap().unwrap().records;
    assert_eq!(records[0].secret.0.len(), records[1].secret.0.len());
    assert_eq!(
        read(&dir.0, |vault| Ok(vault.fitting(&page)))
            .unwrap()
            .exact
            .len(),
        2
    );
}

/// Somebody who can write the file must not get a password to another site.
#[test]
fn secrets_cannot_move_to_another_entry() {
    let dir = TempDir::new();
    let bank = dir.save("https://bank.example", USER, PASSWORD);
    let evil = dir.save("https://evil.example", USER, "x");
    let mut content = file::load(&dir.0).unwrap().unwrap();
    let secret = content.records[0].secret.clone();
    content.records[1].secret = secret;
    file::store(&dir.0, content.next, &content.records).unwrap();
    assert!(matches!(dir.password(evil), Err(Error::Damaged)));
    assert_eq!(dir.password(bank).unwrap(), PASSWORD);

    // Neither with the number of the other entry, nor as another kind.
    let mut moved = content.records.clone();
    moved[0].id = evil;
    moved[1].kind = Kind::Never as u8;
    moved.push(content.records[0].clone());
    file::store(&dir.0, content.next, &moved).unwrap();
    read(&dir.0, |vault| {
        assert_eq!((vault.logins().len(), vault.unreadable()), (1, 2));
        assert_eq!(vault.never().count(), 0);
        Ok(())
    })
    .unwrap();
}

#[test]
fn damaged_entries_do_not_harm_the_others() {
    let dir = TempDir::new();
    dir.save("https://a.example", USER, "1");
    let good = dir.save("https://b.example", USER, PASSWORD);
    let mut content = file::load(&dir.0).unwrap().unwrap();
    content.records[0].about.0[20] ^= 1;
    file::store(&dir.0, content.next, &content.records).unwrap();
    assert_eq!(dir.logins().len(), 1);
    // They stay in the file when something else is written.
    dir.save("https://c.example", USER, "3");
    assert_eq!(dir.password(good).unwrap(), PASSWORD);
    assert_eq!(file::load(&dir.0).unwrap().unwrap().records.len(), 3);
}

#[test]
fn any_damage_to_the_file_is_an_error_and_changes_nothing() {
    let dir = TempDir::new();
    let id = dir.save("https://a.example", USER, PASSWORD);
    let bytes = fs::read(dir.bin()).unwrap();
    for end in 0..bytes.len() {
        fs::write(dir.bin(), &bytes[..end]).unwrap();
        assert!(Vault::open(&dir.0).is_err(), "{end}");
    }
    for at in 0..bytes.len() {
        let mut broken = bytes.clone();
        broken[at] ^= 0x55;
        fs::write(dir.bin(), &broken).unwrap();
        // The next free number is the only thing that may differ.
        let read = dir.password(id);
        assert!(read.is_err() || (8..16).contains(&at), "{at}");
    }
    let mut newer = bytes.clone();
    newer[7] = 2;
    fs::write(dir.bin(), &newer).unwrap();
    let user = site("https://b.example");
    let saved = change(&dir.0, |vault| vault.save_login(&user, "", &"x".into(), 1));
    assert!(matches!(saved, Err(Error::Newer)));
    assert!(fs::read(dir.bin()).unwrap() == newer);
}

#[test]
fn without_the_key_nothing_is_replaced() {
    let dir = TempDir::new();
    dir.save("https://a.example", USER, PASSWORD);
    let before = fs::read(dir.bin()).unwrap();
    let key = dir.0.join("vault.key");
    let good_key = fs::read(&key).unwrap();
    let mut wrong = good_key.clone();
    *wrong.last_mut().unwrap() ^= 1;
    let page = site("https://b.example");
    for key_file in [None, Some(wrong)] {
        match key_file {
            Some(bytes) => fs::write(&key, bytes).unwrap(),
            None => fs::remove_file(&key).unwrap(),
        }
        let saved = change(&dir.0, |vault| vault.save_login(&page, "", &"x".into(), 1));
        assert!(matches!(saved, Err(Error::Locked)));
        assert!(fs::read(dir.bin()).unwrap() == before);
    }
    // A key of another vault does not fit either.
    let other = TempDir::new();
    other.save("https://a.example", USER, "x");
    fs::copy(other.0.join("vault.key"), &key).unwrap();
    assert!(matches!(Vault::open(&dir.0), Err(Error::Locked)));

    erase(&dir.0).unwrap();
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    dir.save("https://a.example", USER, PASSWORD);
    assert_ne!(fs::read(&key).unwrap(), good_key);
}

#[test]
fn a_password_goes_only_where_it_belongs() {
    let dir = TempDir::new();
    let id = dir.save("https://login.example.com", USER, PASSWORD);
    let plain = dir.save("http://example.com", USER, "plain");
    let check = |page: &str, id: Id, exact: bool, related: bool| {
        read(&dir.0, |vault| {
            let page = site(page);
            let is_ok = |related| vault.password_for(id, &page, related).is_ok();
            assert_eq!((is_ok(false), is_ok(true)), (exact, exact || related));
            let (fitting, ids) = (vault.fitting(&page), |list: &[Login]| {
                list.iter().any(|login| login.id == id)
            });
            assert_eq!(ids(&fitting.exact), exact);
            assert_eq!(ids(&fitting.related), related);
            Ok(())
        })
        .unwrap();
    };
    check("https://login.example.com/other/path", id, true, false);
    check("https://login.example.com:443/", id, true, false);
    check("https://login.example.com:8443/", id, false, true);
    check("https://www.example.com/", id, false, true);
    check("https://example.com/", id, false, true);
    // Never without encryption.
    check("http://login.example.com/", id, false, false);
    check("http://example.com/", id, false, false);
    for other in [
        "https://login.example.org/",
        "https://example.com.evil.test/",
        "https://notexample.com/",
        "https://com/",
    ] {
        check(other, id, false, false);
    }
    check("http://example.com/", plain, true, false);
    check("https://example.com/", plain, false, true);

    let shared = dir.save("https://ayse.github.io", USER, "x");
    check("https://mehmet.github.io/", shared, false, false);
    let number = dir.save("http://10.0.0.1", USER, "x");
    check("http://11.0.0.1/", number, false, false);
    check("http://10.0.0.1:81/", number, false, true);
}

#[test]
fn sites_are_only_pages_of_the_web() {
    for text in [
        "fang://settings",
        "data:text/html,x",
        "file:///c:/x",
        "about:blank",
        "x",
    ] {
        assert!(Site::parse(text).is_none(), "{text}");
    }
    let named = site("https://user:pass@EXAMPLE.com:443/a?b#c");
    assert_eq!(named.to_string(), "https://example.com");
    assert_eq!(named.address(), "https://example.com/");
    assert_eq!(site("http://[::1]:81/x").to_string(), "http://[::1]:81");
}

#[test]
fn knows_what_is_new() {
    let dir = TempDir::new();
    let page = site("https://a.example");
    let judge = |user: &str, password: &str, old: &str| {
        read(&dir.0, |vault| {
            vault.judge(&page, user, &password.into(), &old.into())
        })
        .unwrap()
    };
    assert_eq!(judge("ayse", "1", ""), Judgement::New);
    let ayse = dir.save("https://a.example", "ayse", "1");
    assert_eq!(judge("ayse", "1", ""), Judgement::Known(ayse));
    assert_eq!(judge("mehmet", "1", ""), Judgement::New);
    let changed = |judgement| match judgement {
        Judgement::Changed(login) => login.id,
        other => panic!("{other:?}"),
    };
    assert_eq!(changed(judge("ayse", "2", "")), ayse);
    // A form for a new password has no user name.
    assert_eq!(changed(judge("", "2", "")), ayse);
    let mehmet = dir.save("https://a.example", "mehmet", "5");
    assert_eq!(judge("", "2", ""), Judgement::New);
    assert_eq!(changed(judge("", "2", "5")), mehmet);
    assert_eq!(judge("", "5", ""), Judgement::Known(mehmet));

    change(&dir.0, |vault| vault.set_never(&page)).unwrap();
    assert_eq!(judge("ayse", "2", ""), Judgement::Never);
    change(&dir.0, |vault| {
        assert_eq!(vault.never().count(), 1);
        let id = vault.never().next().unwrap().0;
        vault.remove(id);
        Ok(())
    })
    .unwrap();
    assert_eq!(changed(judge("ayse", "2", "")), ayse);
}

#[test]
fn accounts_change_and_keep_their_note() {
    let dir = TempDir::new();
    let page = site("https://a.example");
    let secret = LoginSecret {
        password: "1".into(),
        note: "iki\nsatir".into(),
    };
    let id = change(&dir.0, |vault| vault.add_login(&page, "ayse", &secret, 1)).unwrap();
    let other = dir.save("https://a.example", "mehmet", "2");
    change(&dir.0, |vault| {
        assert_eq!(vault.save_login(&page, "ayse", &"3".into(), 9)?, id);
        let twin = vault.edit_login(id, "mehmet", &"3".into(), 9);
        assert!(matches!(twin, Err(Error::NotAllowed)));
        vault.edit_login(id, "fatma", &"3".into(), 10)?;
        vault.use_login(id, 11)
    })
    .unwrap();
    read(&dir.0, |vault| {
        let login = vault.login(id)?;
        assert_eq!((login.user.as_str(), login.created), ("fatma", 1));
        assert_eq!((login.changed, login.used), (9, 11));
        let secret = vault.login_secret(id)?;
        assert_eq!(
            (secret.password.show(), secret.note.show()),
            ("3", "iki\nsatir")
        );
        assert_eq!(vault.fitting(&page).exact[0].id, id);
        Ok(())
    })
    .unwrap();
    change(&dir.0, |vault| {
        vault.remove(other);
        Ok(())
    })
    .unwrap();
    assert!(matches!(dir.password(other), Err(Error::Missing)));
    // Numbers are not used twice.
    assert!(dir.save("https://a.example", "yeni", "x") > other);
    let long: Secret = "x".repeat(MAX_SECRET + 1).into();
    let saved = change(&dir.0, |vault| vault.save_login(&page, "uzun", &long, 1));
    assert!(matches!(saved, Err(Error::TooLarge)));
}

#[test]
fn makes_good_passwords() {
    let mut seen = std::collections::HashSet::new();
    for longest in [12, 16, 20, 5000] {
        for _ in 0..200 {
            let password = generate(longest).unwrap().unwrap();
            let text = password.show();
            assert_eq!(text.len(), longest.min(20));
            assert!(text.bytes().any(|b| b.is_ascii_lowercase()));
            assert!(text.bytes().any(|b| b.is_ascii_uppercase()));
            assert!(text.bytes().any(|b| b.is_ascii_digit()));
            assert!(text.bytes().any(|b| b.is_ascii_punctuation()));
            assert!(!text.contains(['I', 'l', '1', 'O', '0', ' ', '"', '\'']));
            assert!(seen.insert(text.to_owned()));
        }
    }
    assert!(generate(11).unwrap().is_none());
}

#[test]
fn reads_the_files_of_other_browsers() {
    let chrome = "\u{feff}name,url,username,password,note\r\n\
        a.example,https://a.example/login,ayse,\"a,\"\"b\"\"\",\"iki\nsatir\"\r\n\
        app,android://hash@com.example/,ayse,1,\r\n\
        b.example,https://b.example/,,only,\r\n\
        c.example,https://c.example/,x,,\r\n\r\n";
    let rows = parse(chrome).unwrap();
    assert_eq!(rows.len(), 4);
    let (page, user, secret) = rows[0].as_ref().unwrap();
    assert_eq!(
        (page.to_string().as_str(), user.as_str()),
        ("https://a.example", "ayse")
    );
    assert_eq!(secret.password.show(), "a,\"b\"");
    assert_eq!(secret.note.show(), "iki\nsatir");
    assert!(rows[1].is_none() && rows[2].is_some() && rows[3].is_none());
    // Firefox.
    let firefox = "\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\"\n\
        \"https://a.example\",\"u\",\"p\",,\"https://a.example\"";
    assert_eq!(parse(firefox).unwrap()[0].as_ref().unwrap().1, "u");
    for bad in [
        "",
        "a,b,c",
        "url,username\nx,y",
        "url,username,password\n\"open",
        "url,username,password\n\"a\"b,c,d",
    ] {
        assert_eq!(parse(bad).err(), Some(CsvError), "{bad}");
    }
}

#[test]
fn what_goes_out_comes_back() {
    let dir = TempDir::new();
    let nasty = "  , \"q\" \r\n =1+1 ü";
    dir.save("https://a.example:8443", nasty, nasty);
    dir.save("http://b.example", "", PASSWORD);
    let text = read(&dir.0, export).unwrap();
    assert!(
        text.show()
            .starts_with("name,url,username,password,note\r\na.example,https://a.example:8443/,")
    );
    let rows = parse(text.show()).unwrap();
    let other = TempDir::new();
    let run = |dir: &TempDir| change(&dir.0, |vault| import(vault, &rows, 7)).unwrap();
    assert_eq!(run(&other).added, 2);
    assert_eq!(read(&other.0, export).unwrap(), text);
    assert_eq!(run(&other).same, 2);
    // What is saved wins.
    let changed = dir.save("http://b.example", "", "newer");
    let import = run(&dir);
    assert_eq!((import.same, import.kept, import.added), (1, 1, 0));
    assert_eq!(dir.password(changed).unwrap(), "newer");
}

#[test]
fn an_import_with_an_error_saves_nothing() {
    let dir = TempDir::new();
    let long = "x".repeat(MAX_SECRET + 1);
    let text = format!("url,username,password\nhttps://a.example,u,p\nhttps://b.example,u,{long}");
    let rows = parse(&text).unwrap();
    assert!(change(&dir.0, |vault| import(vault, &rows, 1)).is_err());
    assert!(dir.logins().is_empty());
}
