use super::*;

const RULES: &str = "[Adblock Plus 2.0]
! Title: Test
! Expires: 2 days
||ads.test^$third-party
||tracker.test^
||own.test/ads/
/banner.$image
@@||tracker.test/needed.js
||app.test^$removeparam=ref
||danger.test^$document
##.ad-box
##.common > .ad
###ad-top
a.test##.sidebar-ad
a.test##.x{} body{display:none}
a.test#@#.ad-box
@@||quiet.test^$generichide
";

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

fn shields() -> Shields {
    let shields = Shields::default();
    shields.load([RULES.to_owned()]).unwrap();
    shields
}

fn ask(shields: &Shields, kind: Kind, text: &str, top: &str) -> Decision {
    ask_for(shields, None, kind, text, top)
}

fn ask_for(shields: &Shields, log: Option<&Log>, kind: Kind, text: &str, top: &str) -> Decision {
    let top = url(top);
    shields.decide(&Request {
        url: &url(text),
        top: &top,
        source: (kind != Kind::Document).then_some(&top),
        kind,
        method: "GET",
        log,
    })
}

fn open(shields: &Shields, text: &str) -> Decision {
    ask(shields, Kind::Document, text, text)
}

#[test]
fn blocks_by_kind_and_party() {
    let shields = shields();
    let script = |text| ask(&shields, Kind::Script, text, "https://a.test/");
    assert_eq!(script("https://x.ads.test/1.js"), Decision::Block);
    assert_eq!(script("https://tracker.test/1.js"), Decision::Block);
    assert_eq!(script("https://tracker.test/needed.js"), Decision::Allow);
    assert_eq!(script("https://b.test/banner.js"), Decision::Allow);
    let image = |text| ask(&shields, Kind::Image, text, "https://a.test/");
    assert_eq!(image("https://b.test/banner.png"), Decision::Block);
    let own = |text| ask(&shields, Kind::Script, text, "https://www.ads.test/");
    assert_eq!(own("https://ads.test/1.js"), Decision::Allow);
    assert_eq!(open(&shields, "https://ads.test/"), Decision::Allow);
    assert_eq!(open(&shields, "https://danger.test/"), Decision::Block);
}

#[test]
fn leaves_own_files_unless_aggressive() {
    let shields = shields();
    let ask = || {
        let own = "https://own.test/ads/1.js";
        ask(&shields, Kind::Script, own, "https://own.test/")
    };
    assert_eq!(ask(), Decision::Allow);
    let mut settings = shields.settings();
    settings.blocking = Blocking::Aggressive;
    shields.set_settings(settings);
    assert_eq!(ask(), Decision::Block);
    settings.blocking = Blocking::Off;
    shields.set_settings(settings);
    assert_eq!(ask(), Decision::Allow);
}

/// Changes the rules of the site of `top`.
fn change(shields: &Shields, top: &str, change: impl FnOnce(&mut SiteRules)) {
    let top = url(top);
    let mut rules = shields.site_rules(&top);
    change(&mut rules);
    shields.set_site_rules(site(&top), rules);
}

#[test]
fn counts_for_every_page() {
    let shields = shields();
    let (first, second) = (shields.start_page(), shields.start_page());
    let block = |log: Option<&Log>| {
        let tracker = "https://tracker.test/";
        let decision = ask_for(&shields, log, Kind::Image, tracker, "https://a.test/");
        assert_eq!(decision, Decision::Block);
    };
    block(Some(&first));
    block(Some(&first));
    block(Some(&second));
    block(None);
    assert_eq!((first.count(), second.count()), (2, 1));
    assert_eq!(shields.blocked(), 3);
    assert_eq!(
        first.entries(),
        [Entry {
            kind: Kind::Image,
            address: "https://tracker.test/".into(),
            count: 2
        }]
    );
    let id = first.id();
    assert_eq!(shields.log(id).unwrap().count(), 2);
    drop(first);
    assert!(shields.log(id).is_none());
    shields.start_page();
    assert_eq!(shields.logs().len(), 2);
}

#[test]
fn turns_off_by_site() {
    let shields = shields();
    let ask = |top: &str| ask(&shields, Kind::Script, "https://tracker.test/", top);
    change(&shields, "https://www.a.test/", |rules| rules.off = true);
    for top in [
        "https://a.test/",
        "http://x.a.test./",
        "https://a.test:8443/",
    ] {
        assert_eq!(ask(top), Decision::Allow, "{top}");
    }
    assert_eq!(ask("https://b.test/"), Decision::Block);
    assert_eq!(ask("https://xa.test/"), Decision::Block);
    assert_eq!(open(&shields, "http://a.test/?fbclid=1"), Decision::Allow);
    let sites = shields.sites();
    assert_eq!((sites.len(), sites[0].0.as_str()), (1, "a.test"));
    change(&shields, "https://a.test/", |rules| rules.off = false);
    assert_eq!(ask("https://a.test/"), Decision::Block);
    assert!(shields.sites().is_empty());
    shields.restore_sites(sites);
    assert_eq!(ask("https://a.test/"), Decision::Allow);
}

#[test]
fn blocks_scripts_where_the_person_wants_it() {
    let shields = shields();
    change(&shields, "https://a.test/", |rules| {
        rules.no_scripts = Some(true)
    });
    let own = |top: &str| ask(&shields, Kind::Script, &format!("{top}x.js"), top);
    assert_eq!(own("https://a.test/"), Decision::Block);
    assert_eq!(own("https://b.test/"), Decision::Allow);
    let image = ask(&shields, Kind::Image, "https://a.test/x", "https://a.test/");
    assert_eq!(image, Decision::Allow);
}

#[test]
fn only_blocks_ads_if_wanted() {
    let shields = shields();
    shields.set_settings(Settings {
        only_ads: true,
        ..Settings::default()
    });
    assert_eq!(open(&shields, "http://a.test/?fbclid=1"), Decision::Allow);
    let ad = ask(
        &shields,
        Kind::Image,
        "https://ads.test/",
        "https://a.test/",
    );
    assert_eq!(ad, Decision::Block);
}

#[test]
fn cleans_addresses() {
    let shields = shields();
    let to = |text: &str| Decision::Replace(url(text));
    let page = |text| open(&shields, text);
    let guess = |text: &str| Decision::Guess(url(text));
    assert_eq!(page("https://a.test/?q=1"), Decision::Allow);
    // Bounce, tracking and http in one step.
    let bounce = "https://l.facebook.com/l.php?u=http%3A%2F%2Fa.test%2F%3Futm_source%3Dx";
    assert_eq!(page(bounce), guess("https://a.test/"));
    // Rules of a list.
    assert_eq!(
        page("https://app.test/?ref=1&b=2"),
        to("https://app.test/?b=2")
    );

    // Links inside a site keep their parameters, and forms keep everything.
    let from = url("https://a.test/");
    let link = url("https://a.test/?gclid=1");
    let mut request = Request {
        url: &link,
        top: &from,
        source: Some(&from),
        kind: Kind::Document,
        method: "GET",
        log: None,
    };
    assert_eq!(shields.decide(&request), Decision::Allow);
    request.source = None;
    assert_eq!(shields.decide(&request), to("https://a.test/"));
    request.method = "POST";
    assert_eq!(shields.decide(&request), Decision::Allow);
}

#[test]
fn upgrades_to_https() {
    let shields = shields();
    let old = "http://old.test/";
    assert_eq!(
        open(&shields, old),
        Decision::Guess(url("https://old.test/"))
    );
    let image = |top| ask(&shields, Kind::Image, old, top);
    assert_eq!(
        image("https://a.test/"),
        Decision::Replace(url("https://old.test/"))
    );
    // On an insecure page the image could be meant to be insecure.
    assert_eq!(image("http://a.test/"), Decision::Allow);
    change(&shields, old, |rules| rules.https = Some(Https::Off));
    assert_eq!(open(&shields, old), Decision::Allow);
}

/// Asks for a page like a load that can see redirects.
fn visit(shields: &Shields, log: &Log, text: &str) -> Decision {
    ask_for(shields, Some(log), Kind::Document, text, text)
}

#[test]
fn goes_back_to_http_when_https_does_not_work() {
    let shields = shields();
    let log = shields.start_page();
    let old = "http://old.test/";
    // Nothing was tried, so there is nothing to go back to.
    assert_eq!(
        visit(&shields, &log, "https://start.test/"),
        Decision::Allow
    );
    assert!(!shields.upgrade_failed(&log));
    // The page redirects to an old server.
    visit(&shields, &log, old);
    assert_eq!(log.trying().unwrap().as_str(), old);
    assert!(shields.upgrade_failed(&log));
    shields.restart_page(&log);
    assert_eq!(visit(&shields, &log, old), Decision::Allow);
    assert!(!shields.upgrade_failed(&log));
    // Another host still gets its chance, and strict sites never go back.
    change(&shields, "http://bank.test/", |rules| {
        rules.https = Some(Https::Strict)
    });
    visit(&shields, &log, "http://bank.test/");
    assert!(!shields.upgrade_failed(&log));
    shields.forget_http();
    assert_ne!(visit(&shields, &log, old), Decision::Allow);
}

#[test]
fn does_not_run_in_circles() {
    let shields = shields();
    let log = shields.start_page();
    let page = "http://a.test/";
    // The secure server sends people back to http.
    assert_eq!(
        visit(&shields, &log, page),
        Decision::Guess(url("https://a.test/"))
    );
    assert_eq!(visit(&shields, &log, page), Decision::Allow);
    change(&shields, page, |rules| rules.https = Some(Https::Strict));
    let log = shields.start_page();
    assert_eq!(
        visit(&shields, &log, page),
        Decision::Guess(url("https://a.test/"))
    );
    assert_eq!(visit(&shields, &log, page), Decision::Insecure);
}

#[test]
fn strict_pages_need_the_person_for_http() {
    let shields = shields();
    shields.set_settings(Settings {
        https: Https::Strict,
        ..Settings::default()
    });
    assert_eq!(
        open(&shields, "http://a.test/"),
        Decision::Guess(url("https://a.test/"))
    );
    // Nobody knows where https would be for these.
    for page in ["http://a.test:8080/", "http://8.8.8.8/"] {
        assert_eq!(open(&shields, page), Decision::Insecure);
        shields.accept_http(&url(page));
        assert_eq!(open(&shields, page), Decision::Allow);
    }
    assert_eq!(open(&shields, "http://a.test/"), Decision::Allow);
    for page in [
        "http://localhost:3000/",
        "http://192.168.1.1/",
        "http://100.64.0.9/",
        "http://router/",
    ] {
        assert_eq!(open(&shields, page), Decision::Allow);
    }
}

#[test]
fn hides_elements() {
    let shields = shields();
    let page = shields.cosmetics(&url("https://www.a.test/"));
    // The damaged rule is not among them.
    assert_eq!(page.hide, [".sidebar-ad"]);
    let names = |cosmetics| shields.hide_by_name(cosmetics, ["ad-box", "x"], ["ad-top"]);
    assert_eq!(names(&page), ["#ad-top"]);
    let other = shields.cosmetics(&url("https://b.test/"));
    assert_eq!(names(&other).len(), 2);
    let quiet = shields.cosmetics(&url("https://quiet.test/"));
    assert!(!quiet.generic && names(&quiet).is_empty());
    assert_eq!(
        hiding_css(&page.hide),
        ".sidebar-ad { display: none !important; }\n"
    );
    change(&shields, "https://a.test/", |rules| rules.off = true);
    assert!(shields.cosmetics(&url("https://a.test/")).hide.is_empty());
}

#[test]
fn keeps_the_old_rules_when_the_new_ones_are_bad() {
    let shields = shields();
    let blocks = || {
        let ad = "https://ads.test/";
        ask(&shields, Kind::Image, ad, "https://a.test/") == Decision::Block
    };
    let page = shields.load(["! x".to_owned(), "<!DOCTYPE html>".to_owned()]);
    assert_eq!(page, Err(ListError::NotAList));
    for page in ["<!DOCTYPE html>", "", "Please log in"] {
        assert!(check_download(page).is_err());
    }
    assert!(blocks());

    let saved = compile([RULES.to_owned()]).unwrap();
    shields.load(["! nothing".to_owned()]).unwrap();
    assert!(!blocks());
    assert_eq!(
        shields.restore(saved[..50].to_vec()),
        Err(ListError::DamagedData)
    );
    shields.restore(saved).unwrap();
    assert!(blocks());
    assert_eq!(update_interval(RULES).as_secs(), 2 * 24 * 60 * 60);
}

#[test]
fn does_not_trust_the_structure_of_saved_rules() {
    let shields = shields();
    let saved = compile([RULES.to_owned()]).unwrap();
    let broken = |change: &dyn Fn(&mut [u8])| {
        let mut data = saved.clone();
        change(&mut data[32..]);
        // Whoever changes the data can also make the checksum fit.
        let hash = seahash::hash(&data[32..]).to_le_bytes();
        data[8..16].copy_from_slice(&hash);
        data
    };
    assert!(shields.restore(broken(&|_| {})).is_ok());
    // The start of the data says where everything else is.
    let far = broken(&|data| data[..4].copy_from_slice(&0x7fff_fff0_u32.to_le_bytes()));
    assert_eq!(shields.restore(far), Err(ListError::DamagedData));
    // Other changes are refused, harmless, or end in a panic because something is not sorted.
    // They never lead out of the data, which would end the whole test program.
    for at in (0..saved.len() - 32).step_by(5) {
        let data = broken(&|data| data[at] ^= 0xff);
        let _ = std::panic::catch_unwind(|| {
            let shields = Shields::default();
            if shields.restore(data).is_ok() {
                ask(
                    &shields,
                    Kind::Image,
                    "https://x.ads.test/1.png",
                    "https://a.test/",
                );
            }
        });
    }
    let mut damaged = saved.clone();
    damaged[40] ^= 1;
    assert!(shields.restore(damaged).is_err());
    assert!(shields.restore(vec![0; 20]).is_err());
    assert!(shields.restore(Vec::new()).is_err());
}

#[test]
fn knows_rules_from_other_text() {
    for rule in [
        "||ads.test^",
        "@@||a.test^$script",
        "a.test##.ad",
        "/banner/*",
    ] {
        assert!(is_rule(rule), "{rule}");
    }
    for text in [
        "",
        "! comment",
        "a.test##.x\n||b.test^",
        "||a.test^$nosuchoption",
    ] {
        assert!(!is_rule(text), "{text}");
    }
}

#[test]
fn chooses_lists_by_language() {
    let names = |locale| {
        let lists = LISTS.iter().filter(move |list| list.is_default(locale));
        lists.map(|list| list.name).collect::<Vec<_>>()
    };
    assert_eq!(names("en-US"), ["EasyList", "EasyPrivacy"]);
    assert_eq!(
        names("tr-TR"),
        ["EasyList", "EasyPrivacy", "AdGuard Turkish"]
    );
    for list in LISTS {
        assert!(list.url.starts_with("https://") && !list.licence.is_empty());
    }
}
