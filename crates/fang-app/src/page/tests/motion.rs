//! Transitions and animations of pages, and that only what they change is painted.

use super::*;

/// What the window shows: only new pixels are copied.
struct Screen(Vec<u32>);

impl Screen {
    fn new() -> Self {
        Self(vec![0; (SIZE.0 * SIZE.1) as usize])
    }

    /// Shows the page like the window does. Gives the number of new pixels.
    fn show(&mut self, page: &mut Loaded, look: Look) -> u32 {
        page.show(look, SIZE, LONG);
        let fresh = page.take_fresh();
        if let Some(area) = fresh {
            let (width, height) = (area.width as usize, area.height as usize);
            let mut pixels = vec![0; width * height];
            let mut canvas = fang_paint::Canvas {
                pixels: &mut pixels,
                width,
                height,
            };
            assert!(page.copy_part(&mut canvas, (area.x, area.y)));
            let first = (area.y * SIZE.0 + area.x) as usize;
            let rows = self.0[first..].chunks_mut(SIZE.0 as usize);
            for (row, part) in rows.zip(pixels.chunks(width)) {
                row[..width].copy_from_slice(part);
            }
        }
        let mut all = vec![0; self.0.len()];
        assert!(page.copy_to(&mut all, SIZE.0 as usize));
        let wrong = self.0.iter().zip(&all).position(|(a, b)| a != b);
        assert_eq!(wrong, None, "changed outside of {fresh:?}");
        fresh.map_or(0, |area| area.width * area.height)
    }

    /// Shows the page until nothing moves for some time. Gives the number of pictures, and of
    /// new pixels in the one with the most.
    fn follow(&mut self, test: &mut Test, looks: &[Look]) -> (u32, u32) {
        let (mut count, mut most) = (0, 0);
        let mut looks = looks.iter().cycle();
        let start = Instant::now();
        while let Ok(Event::News(_)) = test.events.recv_timeout(Duration::from_millis(400)) {
            assert!(start.elapsed() < LONG, "it does not end");
            let page = test.page.as_mut().unwrap();
            page.update();
            if page.take_painted() {
                let new = self.show(page, *looks.next().unwrap());
                (count, most) = (count + u32::from(new > 0), most.max(new));
            }
        }
        (count, most)
    }

    /// Everything that was painted bit by bit must look like painted at once.
    fn check(&mut self, page: &mut Loaded, look: Look) {
        self.show(page, look);
        page.rest();
        let whole = pixels(page, look);
        let wrong = self.0.iter().zip(&whole).position(|(a, b)| a != b);
        let place = wrong.map(|at| (at % SIZE.0 as usize, at / SIZE.0 as usize));
        assert_eq!(place, None, "wrong at x, y");
    }
}

const MOVES: &str = "<meta charset=utf-8><style>body{margin:0;font:14px/20px serif}\
    div{transition:all .3s;margin:4px 20px;border-bottom:.4px solid red}\
    body:hover .a{transform:translate(30.3px,3px) rotate(10deg)}\
    body:hover .b{opacity:.3;box-shadow:0 0 9px 3px #080}\
    body:hover .c{color:red;background:#ff0;border-radius:9px}\
    body:hover .d{padding-left:40px;font-size:18px}\
    body:hover .e path{fill:#00f;transform:translateX(5px)}\
    .e path{transition:all .3s}\
    .f{animation:f .35s 2 alternate}@keyframes f{to{transform:scale(1.5);background:pink}}\
    </style><div class=a>eins <b>zwei</b></div><div class=b>drei</div>\
    <div class=c>vier f\u{fc}nf</div><div class=d>sechs</div>\
    <div class=e><svg width=30 height=20><path d='M0 0h10v10H0z'/></svg></div>\
    <div class=f>sieben</div><p style=height:900px>";

#[test]
fn moving_things_leave_no_traces() {
    for scale in [1.0, 1.25, 1.5] {
        let mut test = html(MOVES);
        test.complete();
        let away = Look { scale, ..LOOK };
        let over = Look {
            pointer: Some((5.0, 100.0)),
            ..away
        };
        let mut screen = Screen::new();
        for look in [away, over, away] {
            let page = test.page.as_mut().unwrap();
            screen.show(page, look);
            let (count, _) = screen.follow(&mut test, &[look]);
            assert!(count >= 3, "{count} pictures for {look:?}");
            screen.check(test.page.as_mut().unwrap(), look);
        }
        // The page moves at the same time.
        let looks = [0.0, 3.0, 9.4, 30.7, 12.0].map(|scroll| Look { scroll, ..over });
        screen.show(test.page.as_mut().unwrap(), looks[0]);
        screen.follow(&mut test, &looks);
        screen.check(test.page.as_mut().unwrap(), looks[2]);
    }
}

#[test]
fn paints_only_what_moves() {
    let mut test = html(
        "<style>i{position:absolute;left:50px;top:50px;width:20px;height:20px;background:red;\
         animation:t .5s linear}@keyframes t{to{transform:rotate(1turn)}}</style><p>text<i>",
    );
    test.complete();
    let mut screen = Screen::new();
    screen.show(test.page.as_mut().unwrap(), LOOK);
    let (count, most) = screen.follow(&mut test, &[LOOK]);
    assert!((5..=40).contains(&count), "{count} pictures");
    assert!(most <= 32 * 32, "{most} pixels");
}

#[test]
fn nothing_runs_for_what_nobody_sees() {
    let mut test = html(
        "<style>i{position:absolute;top:900px;width:20px;height:20px;background:red;\
         animation:t .1s infinite}@keyframes t{to{transform:rotate(1turn);opacity:0}}\
         </style><p>text<i>",
    );
    test.complete();
    let mut screen = Screen::new();
    screen.show(test.page.as_mut().unwrap(), LOOK);
    let (count, _) = screen.follow(&mut test, &[LOOK]);
    assert!(count < 3, "{count} pictures");
    let look = Look {
        scroll: 800.0,
        ..LOOK
    };
    screen.show(test.page.as_mut().unwrap(), look);
    let news = |test: &Test| {
        let mut count = 0;
        while count < 5 && test.events.recv_timeout(Duration::from_millis(400)).is_ok() {
            count += 1;
        }
        count
    };
    assert!(news(&test) > 0, "it moves when it is seen");
    // A page in the background stands still.
    test.page.as_mut().unwrap().rest();
    while test.events.recv_timeout(Duration::from_millis(100)).is_ok() {}
    assert_eq!(news(&test), 0);
}

#[test]
fn scripts_hear_when_something_ends() {
    let mut test = html(
        "<style>p{transition:margin-left .1s}p.on{margin-left:9px}\
         i{animation:x .1s 2}@keyframes x{to{opacity:0}}</style><p>a<i>b</i></p>\
         <script>let all = '';\
         for (let name of ['transitionrun', 'transitionstart', 'transitionend', 'animationstart',\
         'animationiteration', 'animationend']) document.addEventListener(name, e => {\
         all += e.target.localName + ':' + e.type.slice(-5) + ':' +\
         (e.propertyName || e.animationName) + ':' + e.elapsedTime.toFixed(1) + ' ';\
         if (name == 'animationend') document.querySelector('p').className = 'on';\
         if (name == 'transitionend') document.title = all;\
         })</script>",
    );
    test.complete();
    Screen::new().show(test.page.as_mut().unwrap(), LOOK);
    let start = Instant::now();
    while &*test.page.as_ref().unwrap().title == "" && start.elapsed() < LONG {
        let news = test.events.recv_timeout(Duration::from_secs(2));
        news.expect("no news");
        let page = test.page.as_mut().unwrap();
        page.update();
        if page.take_painted() {
            page.show(LOOK, SIZE, LONG);
        }
    }
    assert_eq!(
        &*test.page.as_ref().unwrap().title,
        "i:start:x:0.0 i:ation:x:0.1 i:onend:x:0.2 p:onrun:margin-left:0.0 \
         p:start:margin-left:0.0 p:onend:margin-left:0.1"
    );
}
