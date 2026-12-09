"""HTML rendering.

Built around the three things that actually exist in a student's day, in order of how
often he needs them:

  1. the next thing  — one sentence, the largest element on the page
  2. the week        — a timetable, drawn as a grid, because that is what a
                       timetable is
  3. the term        — progress through a bounded thing with an end

Everything else is subordinate to those. Earlier versions stacked information in
rows under tracked-out capital labels, which is a dashboard kit rather than a
design, and read as generic.

Light only, and deliberately not white: the page ground is a soft cool grey with
white cards on top. Course colour carries all the chroma; the interface chrome
stays neutral so colour always means something.

Motion is one orchestrated page-load — sections rise and fade, staggered — plus
a pulse on the live indicator and a press on the tick. Nothing else moves.
Everything animated is opacity or transform only, so the 2009 GeForce 9400 in
the Mac mini can composite it, and all of it is disabled under
prefers-reduced-motion.

Type leads with -apple-system so it renders natively on a phone, the primary device,
and falls back to Cantarell on the board machine.

Every time is computed in campus time, never the host clock, which is wrong.
"""
import html
import re
import urllib.parse
from datetime import date, datetime, timedelta, timezone

from . import coursesite, dining, lectures, timetable
from .ics import ALL_DAY_TIME

CSS = r"""
*,*::before,*::after{box-sizing:border-box;margin:0;padding:0}
:root{
  --bg:#F3F4F6; --card:#FFFFFF; --sunk:#F8F9FA;
  --ink:#191D24; --ink2:#464F5B; --mut:#8A929E;
  --line:#E7E9ED; --hair:#F0F1F4; --past:#CBD2DA;
  --live:#2C6E63; --live-bg:#E4F0EE;
  --due:#A2621C; --late:#AC3646;
  --c0:#2F62C4; --c0b:#E9EEFB; --c1:#7042B8; --c1b:#F1EAFA;
  --c2:#AF3A72; --c2b:#FBEAF2; --c3:#3B7A31; --c3b:#EAF4E8;
  --c4:#12707A; --c4b:#E5F1F2; --c5:#8C5A22; --c5b:#F7EFE4;
  --c6:#454FA0; --c6b:#EBEDF8;
  --font:-apple-system,BlinkMacSystemFont,"Segoe UI",Cantarell,"Noto Sans","DejaVu Sans",sans-serif;
  --r:16px; --r2:11px;
  --shadow:0 1px 2px rgba(20,26,38,.05), 0 6px 18px -6px rgba(20,26,38,.10);
  --pad:18px;
}
html{-webkit-text-size-adjust:100%}
body{background:var(--bg);color:var(--ink);font-family:var(--font);font-size:16px;
     line-height:1.45;padding:0 var(--pad) 64px;
     -webkit-font-smoothing:antialiased;-moz-osx-font-smoothing:grayscale}
/* Clear of the notch in landscape and the home bar, on the phone's home-screen
   app (viewport-fit=cover). A browser without env() keeps the line above. */
body{padding:env(safe-area-inset-top) max(var(--pad),env(safe-area-inset-right))
     calc(64px + env(safe-area-inset-bottom)) max(var(--pad),env(safe-area-inset-left))}
/* Break a run of text that can't fit, wherever it has to. One unbreakable
   title (a file name, a link in a mail subject) made the page 676px wide, so
   a phone scrolled sideways, or zoomed out until everything was tiny.
   word-break:break-word is the older spelling, for Safari before 15.4. */
body{word-break:break-word;overflow-wrap:anywhere}
.wrap{max-width:1180px;margin:0 auto}
a{color:inherit;text-decoration:none}
button{font:inherit}
a:focus-visible,button:focus-visible{outline:2px solid var(--live);outline-offset:3px;
                                     border-radius:6px}
.n{font-variant-numeric:tabular-nums}

/* motion: one orchestrated load, nothing else */
@keyframes rise{from{opacity:0;transform:translateY(9px)}to{opacity:1;transform:none}}
@keyframes glow{0%,100%{opacity:1}50%{opacity:.35}}
.rv{animation:rise .44s cubic-bezier(.22,.72,.28,1) both}
.d1{animation-delay:.06s}.d2{animation-delay:.12s}.d3{animation-delay:.18s}
.d4{animation-delay:.24s}.d5{animation-delay:.30s}

/* --- top bar --- */
.bar{display:flex;justify-content:space-between;align-items:center;gap:14px;
     padding:16px 0 14px}
.brand{display:flex;align-items:center;gap:9px;font-size:15px;font-weight:600;
       letter-spacing:-.01em}
.pip{width:9px;height:9px;border-radius:50%;background:var(--live);flex:none;
     animation:glow 3.4s ease-in-out infinite}
.stamp{font-size:14px;color:var(--mut);white-space:nowrap}
.stamp b{color:var(--ink2);font-weight:600}
.stamp .ds{display:none}

/* --- hero: the next thing --- */
.hero{background:var(--card);border-radius:var(--r);padding:22px 24px 20px;
      box-shadow:var(--shadow)}
.hero .k{font-size:13px;color:var(--live);font-weight:600;letter-spacing:.01em}
.hero .row{display:flex;align-items:baseline;gap:14px;flex-wrap:wrap;margin-top:7px}
.hero .code{font-size:36px;font-weight:700;letter-spacing:-.035em;line-height:1.02}
.hero .cd{margin-left:auto;font-size:17px;font-weight:600;color:var(--live);
          background:var(--live-bg);padding:5px 12px;border-radius:99px;white-space:nowrap}
.hero .ttl{font-size:16px;color:var(--ink2);margin-top:5px}
.hero .meta{font-size:15px;color:var(--mut);margin-top:9px}
.hero.idle .code{font-size:22px;font-weight:600;color:var(--ink2);letter-spacing:-.02em}
.prog{height:4px;background:var(--hair);border-radius:99px;margin-top:18px;overflow:hidden}
.prog i{display:block;height:100%;background:var(--live);border-radius:99px}

/* --- day chips --- */
.days{display:flex;gap:8px;margin:20px 0 4px;overflow-x:auto;padding-bottom:4px;
      scrollbar-width:none}
.days::-webkit-scrollbar{display:none}
/* Shared widths, so a phone shows the whole week; below ~360px the row scrolls. */
.chip{flex:1 1 0;min-width:40px;background:var(--card);border:1px solid var(--line);
      border-radius:var(--r2);padding:9px 6px 8px;text-align:center}
.chip .w{font-size:11px;color:var(--mut);letter-spacing:.02em}
.chip .n{display:block;font-size:19px;font-weight:600;margin-top:1px;letter-spacing:-.02em}
.chip .ld{display:flex;gap:3px;justify-content:center;margin-top:6px;height:4px}
.chip .ld i{width:4px;height:4px;border-radius:50%;background:var(--mut);opacity:.42}
.chip.today{background:var(--ink);border-color:var(--ink)}
.chip.today .w,.chip.today .n{color:var(--card)}
.chip.today .ld i{background:var(--card)}
.chip.off{opacity:.5}
.chip.focus{border-color:var(--ink);box-shadow:inset 0 0 0 1px var(--ink)}
.chip.today.focus{box-shadow:0 0 0 2px var(--bg),0 0 0 3px var(--ink)}
.chip:hover{border-color:var(--ink2)}
.chip.today:hover{border-color:var(--ink)}

/* --- cards --- */
/* minmax(0,1fr), not 1fr: a 1fr track never shrinks below its widest child,
   which pushed the phone layout to 499px and made the page scroll sideways. */
.cols{display:grid;grid-template-columns:minmax(0,1fr);gap:16px;margin-top:16px}
.cols .main{display:flex;flex-direction:column;gap:16px;min-width:0}
.card{background:var(--card);border-radius:var(--r);box-shadow:var(--shadow);
      padding:20px var(--pad2,22px);scroll-margin-top:12px}
.ch{display:flex;justify-content:space-between;align-items:center;gap:12px;
    margin-bottom:14px}
.ch h2{font-size:17px;font-weight:650;letter-spacing:-.015em}
.ch .sub{font-size:13px;color:var(--mut)}
.ch.dy,.dsub{display:none}
.dsub{font-size:13px;color:var(--mut);margin:-9px 0 12px}
.nav{display:flex;gap:6px;align-items:center}
.nav a{border:1px solid var(--line);border-radius:8px;min-width:32px;height:32px;
       display:inline-flex;align-items:center;justify-content:center;color:var(--ink2);
       font-size:14px;padding:0 10px}
.nav a:hover{border-color:var(--ink2)}
.nav a.on{background:var(--ink);border-color:var(--ink);color:var(--card);font-weight:600}

/* --- timetable grid --- */
.tt{border:1px solid var(--line);border-radius:var(--r2);overflow:hidden}
.tth{display:grid;grid-template-columns:42px repeat(5,1fr);background:var(--sunk);
     border-bottom:1px solid var(--line)}
.tth div{padding:9px 4px;font-size:12px;text-align:center;color:var(--mut)}
.tth div b{display:block;font-size:15px;font-weight:600;color:var(--ink2);
           letter-spacing:-.02em;margin-top:1px}
.tth div.t0{background:var(--ink)}
.tth div.t0,.tth div.t0 b{color:var(--card)}
.ttg{display:grid;grid-template-columns:42px repeat(5,1fr);position:relative}
.hr{grid-column:1;font-size:11px;color:var(--mut);text-align:right;padding:1px 7px 0 0;
    border-top:1px solid var(--hair)}
.cl{border-top:1px solid var(--hair);border-left:1px solid var(--hair)}
.blk{margin:2px 3px;border-radius:8px;padding:6px 8px;overflow:hidden;min-width:0;
     border-left:3px solid currentColor;background:var(--bl,var(--sunk))}
.blk .c{font-size:13px;font-weight:650;letter-spacing:-.015em;white-space:nowrap;
        overflow:hidden;text-overflow:ellipsis}
.blk .r{font-size:11px;color:var(--ink2);opacity:.8;white-space:nowrap;overflow:hidden;
        text-overflow:ellipsis;margin-top:1px}
.blk.gone{opacity:.42}
.nb{grid-column:2/7;height:0;border-top:2px solid var(--late);z-index:4;position:relative}
.nb span{position:absolute;left:-38px;top:-8px;font-size:10px;color:var(--late);
         background:var(--card);padding:0 3px;font-weight:600}

/* --- one day's classes (the phone's form of the timetable) --- */
.dl{display:none}
.ev{display:grid;grid-template-columns:60px minmax(0,1fr);gap:12px;padding:12px 0;
    border-bottom:1px solid var(--hair)}
.ev:first-child{padding-top:2px}
.ev:last-child{border-bottom:0;padding-bottom:0}
.ev .t{font-size:15px;font-weight:600;line-height:1.2;font-variant-numeric:tabular-nums}
.ev .t small{display:block;font-size:12px;color:var(--mut);font-weight:400;
             white-space:nowrap;margin-top:2px}
.ev .b{border-left:3px solid currentColor;padding-left:12px}
.ev .c{font-size:17px;font-weight:650;letter-spacing:-.015em;color:var(--ink)}
.ev .c em{font-style:normal;font-size:12px;font-weight:650;color:var(--live);
          background:var(--live-bg);padding:2px 8px;border-radius:99px;margin-left:8px;
          vertical-align:2px;letter-spacing:0}
.ev .r{font-size:14px;color:var(--ink2);margin-top:1px}
.ev .i{font-size:13px;color:var(--mut);margin-top:1px}
.ev .p{margin-top:5px;font-size:14px}
.ev .p a{color:var(--live);font-weight:500;border-bottom:1px solid currentColor}
.ev.gone{opacity:.45}

/* --- work --- */
.grp{font-size:13px;font-weight:600;color:var(--mut);padding:16px 0 7px}
.grp:first-child{padding-top:0}
.grp.late{color:var(--late)}
.it{display:grid;grid-template-columns:minmax(0,1fr) 38px;gap:12px;align-items:center;
    padding:11px 0;border-bottom:1px solid var(--hair)}
.it:last-child{border-bottom:0}
.it .w{font-size:15.5px;line-height:1.35}
.it .kd{color:var(--mut);font-size:13px}
.it .q{color:var(--ink2);font-size:13px;font-style:italic;margin-top:4px;line-height:1.35}
.it .m{color:var(--mut);font-size:13px;margin-top:4px;display:flex;gap:8px;
       align-items:center;flex-wrap:wrap}
/* A tag rather than a trailing "· quiz": wrapped under a long title, the dot
   was left at the start of a line of its own. */
.it .m .kd{font-size:12px;color:var(--ink2);background:var(--hair);border-radius:5px;
           padding:0 6px;line-height:18px}
.it .m .kd.wait{color:var(--due);background:none;padding:0;font-weight:600}
.it .at{font-variant-numeric:tabular-nums}
.it.soon .at{color:var(--due);font-weight:600}
.it.late .at{color:var(--late);font-weight:600}
.tick{width:34px;height:34px;border-radius:9px;border:1px solid var(--line);
      background:var(--card);color:var(--mut);font-size:15px;line-height:1;cursor:pointer;
      transition:transform .12s ease,border-color .12s ease,color .12s ease}
.tick:hover{color:var(--live);border-color:var(--live)}
.tick:active{transform:scale(.9)}
.dot{width:7px;height:7px;border-radius:50%;display:inline-block;flex:none}
.done .w{text-decoration:line-through;text-decoration-thickness:1px;color:var(--mut)}

.li{padding:11px 0;border-bottom:1px solid var(--hair)}
.li:last-child{border-bottom:0}
.li .h{font-size:15px;line-height:1.4}
.li .m{color:var(--mut);font-size:13px;margin-top:3px;display:flex;gap:4px 7px;align-items:center;
       flex-wrap:wrap}
.li .m .at{white-space:nowrap}
.li.unread .h{font-weight:650}
.li.read{opacity:.62}
.gr{display:flex;justify-content:space-between;align-items:baseline;padding:10px 0;
    border-bottom:1px solid var(--hair)}
.gr:last-child{border-bottom:0}
.gr .v{font-size:17px;font-weight:650;font-variant-numeric:tabular-nums}
.gr .g{color:var(--mut);font-size:13px;margin-left:5px;font-weight:400}
.empty{color:var(--mut);font-size:15px;padding:6px 0 2px}
.more{color:var(--mut);font-size:13.5px;padding:14px 0 2px}
/* The delete sits before the tick, so every tick lines up at the right edge. */
.it.local{grid-template-columns:minmax(0,1fr) 30px 38px;gap:8px}
.del{width:28px;height:34px;border:0;background:none;color:var(--mut);font-size:16px;
     cursor:pointer;border-radius:8px;line-height:1}
.del:hover{color:var(--late)}
/* 16px type in the inputs: under that, iOS zooms the page in on focus and
   leaves it zoomed. */
.addf{display:flex;gap:8px;margin-top:14px;padding-top:14px;border-top:1px solid var(--hair)}
.it + .addf{margin-top:0;border-top:0}
.addf:first-child{margin-top:0;padding-top:0;border-top:0}
.addf input[type=text]{flex:1;min-width:0;font:inherit;font-size:16px;padding:10px 12px;
     border:1px solid var(--line);border-radius:var(--r2);background:var(--sunk);color:var(--ink)}
.addf input[type=date]{font:inherit;font-size:16px;padding:9px 10px;border:1px solid var(--line);
     border-radius:var(--r2);background:var(--sunk);color:var(--ink);width:150px;min-width:0}
.addf input:focus{outline:2px solid var(--live);outline-offset:1px;background:var(--card)}
.addf button{font:inherit;font-size:15px;font-weight:600;padding:10px 16px;border:0;
     border-radius:var(--r2);background:var(--ink);color:var(--card);cursor:pointer;
     transition:transform .12s ease,opacity .12s ease}
.addf button:hover{opacity:.9}
.addf button:active{transform:scale(.97)}
.leave{margin-top:9px;font-size:14px;color:var(--due);font-weight:600}
.srcs{display:flex;gap:14px;flex-wrap:wrap}
.srcs b{font-weight:400}
.srcs .s{color:var(--mut)}
.srcs .s.old{color:var(--due);font-weight:600}
.note{border:1px solid var(--line);border-left:3px solid var(--due);border-radius:var(--r2);
      padding:14px 16px;font-size:15px;line-height:1.55;background:var(--sunk)}
.note code{background:var(--card);padding:2px 6px;border-radius:5px;font-size:13px;
           border:1px solid var(--line)}
.chg{background:var(--live-bg);border-radius:var(--r2);padding:12px 15px;margin-bottom:14px}
.chg .r{padding:3px 0;font-size:14px;color:var(--ink2)}
.chg .tg{color:var(--live);font-weight:650;margin-right:8px;font-size:13px}
.chg .tg.mv{color:var(--due)}

/* --- dining --- */
.mn{margin:-4px 0 4px;flex-wrap:wrap}
.st{padding:10px 0;border-bottom:1px solid var(--hair)}
.st:last-child{border-bottom:0}
.st .sn{font-size:13px;font-weight:600;color:var(--mut)}
.st .sd{font-size:15px;line-height:1.45;margin-top:2px}
.st .x{color:var(--mut)}
.mk{font-style:normal;font-size:11px;font-weight:650;color:var(--mut);margin-left:4px}
.mf .mk{margin:0}
.mf + .mf{padding-top:4px}
.mf a{border-bottom:1px solid currentColor}

/* --- term progress --- */
.term{background:var(--card);border-radius:var(--r);box-shadow:var(--shadow);
      padding:18px 22px;margin-top:16px}
.term .top{display:flex;justify-content:space-between;align-items:baseline;flex-wrap:wrap;
           gap:3px 14px;font-size:13px;color:var(--mut);margin-bottom:11px}
.term .top b{color:var(--ink);font-size:15px;font-weight:650;letter-spacing:-.01em}
.tbar{display:flex;gap:2px;height:26px;align-items:flex-end}
.tw{flex:1;background:var(--hair);border-radius:3px;height:9px;position:relative}
.tw.p{background:var(--past)}
.tw.c{background:var(--live);height:20px}
.tw i{position:absolute;left:0;right:0;bottom:-15px;text-align:center;font-size:9px;
      color:var(--mut);font-style:normal}
.tw.c i{color:var(--live);font-weight:700}
.term .lg{display:flex;gap:16px;font-size:12px;color:var(--mut);margin-top:22px}

/* --- login --- */
.gate{max-width:330px;margin:14vh auto 0}
.gate .card{padding:28px 26px}
.gate h1{font-size:25px;font-weight:700;letter-spacing:-.03em;display:flex;
         align-items:center;gap:10px}
.gate p{color:var(--mut);font-size:15px;margin:7px 0 20px}
.gate input{width:100%;font:inherit;font-size:16px;padding:13px 14px;
            border:1px solid var(--line);border-radius:var(--r2);background:var(--sunk);
            color:var(--ink)}
.gate input:focus{outline:2px solid var(--live);outline-offset:1px;background:var(--card)}
.gate button{width:100%;margin-top:10px;font-size:16px;font-weight:650;padding:13px;
             border:0;border-radius:var(--r2);background:var(--ink);color:var(--card);
             cursor:pointer;transition:transform .12s ease,opacity .12s ease}
.gate button:hover{opacity:.9}
.gate button:active{transform:scale(.985)}
.gate .err{color:var(--late);font-size:14.5px;margin-bottom:12px}

footer a{border-bottom:1px solid currentColor}
footer{color:var(--mut);font-size:12px;padding:22px 2px 0;display:flex;
       justify-content:space-between;gap:12px;flex-wrap:wrap}

@media (max-width:860px){
  .hero .code{font-size:30px}
  .hero .cd{margin-left:0;font-size:15px}
  .card{--pad2:17px}
  .term{padding:16px 17px}
  /* One column: the cards of both columns in one list, and what is already
     finished at the bottom rather than above the calendar and mail. */
  .cols .main,.cols .side{display:contents}
  .cols .fin{order:1}
}
/* A phone. The week grid is unreadable at this width, so it becomes one day
   at a time, picked with the chips. */
@media (max-width:699px){
  .tt,.ch.wk{display:none}
  .dl{display:block}
  .ch.dy{display:flex}
  .dsub{display:block}
  .stamp .dlong{display:none}
  .stamp .ds{display:inline}
  .days{gap:5px}
  .chip{min-width:0;padding:8px 2px 7px}
  .chip.pick{border-color:var(--ink);box-shadow:inset 0 0 0 1px var(--ink)}
  .hero{padding:20px 20px 18px}
  .tick{width:38px;height:38px}
  .it{grid-template-columns:minmax(0,1fr) 40px}
  .it.local{grid-template-columns:minmax(0,1fr) 32px 40px}
  .del{width:32px;height:38px}
  .addf{flex-wrap:wrap}
  .addf input[type=text]{flex:1 1 100%}
  .addf input[type=date]{flex:1 1 auto;width:auto}
}
@media (min-width:861px){
  :root{--pad:28px}
  .cols{grid-template-columns:minmax(0,1fr) 336px;gap:18px;align-items:start}
  .cols .side{display:flex;flex-direction:column;gap:16px}
}
@media (prefers-reduced-motion:reduce){
  *{animation:none !important;transition:none !important}
}
"""

GRID_START_MIN = 8 * 60
GRID_END_MIN = 17 * 60
SLOT = 15
COURSE = [("var(--c0)", "var(--c0b)"), ("var(--c1)", "var(--c1b)"),
          ("var(--c2)", "var(--c2b)"), ("var(--c3)", "var(--c3b)"),
          ("var(--c4)", "var(--c4b)"), ("var(--c5)", "var(--c5b)"),
          ("var(--c6)", "var(--c6b)")]


def colour_map(schedule):
    """Stable (ink, tint) per course, by position in the timetable rather than a
    hash, so neighbouring courses stay distinct and never shift between loads."""
    return {c.get("code", ""): COURSE[i % len(COURSE)]
            for i, c in enumerate(schedule.get("courses") or [])}


def ink_of(course, colours):
    pair = (colours or {}).get(course)
    return pair[0] if pair else "var(--mut)"


def dot(course, colours):
    return f'<span class="dot" style="background:{ink_of(course, colours)}"></span>'


def esc(text):
    return html.escape(str(text or ""))


_SCHEME = re.compile(r"^([a-z][a-z0-9+.\-]*):", re.I)


def safe_url(url):
    """The URL if it is http(s) or relative, else None.

    esc() makes a string safe inside an attribute, not safe to follow. The
    course site is someone else's page and the mail drop file comes from another
    host, and either could hand over a javascript: link. Browsers ignore tabs,
    newlines and leading control characters in a scheme, so those are stripped
    before looking at it."""
    url = str(url or "").strip()
    if not url:
        return None
    match = _SCHEME.match(re.sub(r"[\x00-\x20\x7f]", "", url))
    if match and match.group(1).lower() not in ("http", "https"):
        return None
    return url


def link(text_html, url):
    """`text_html` (already escaped) as a link when the URL is safe to follow."""
    url = safe_url(url)
    return f'<a href="{esc(url)}">{text_html}</a>' if url else text_html


def parse_utc(value):
    if not value:
        return None
    text = str(value).replace("Z", "+00:00")
    try:
        parsed = datetime.fromisoformat(text)
    except ValueError:
        return None
    return parsed.replace(tzinfo=timezone.utc) if parsed.tzinfo is None else parsed


def day_word(due, now):
    """"today", "tomorrow", a weekday this week, or a date further out."""
    if due.date() == now.date():
        return "today"
    if due.date() == (now + timedelta(days=1)).date():
        return "tomorrow"
    if 0 < (due.date() - now.date()).days < 7:
        return due.strftime("%a")
    return due.strftime("%-d %b")


def due_label(due, now, with_day=False):
    """When something is due, relative to now.

    Lateness is measured in elapsed time: counted in calendar days, something
    six minutes late at 00:05 read "1d late". Under the Today and Tomorrow
    headings the clock alone is enough; `with_day` is for lists with no
    headings, where "3:00 pm" could be today or tomorrow."""
    delta = timetable.elapsed(now, due)
    mins = int(delta.total_seconds() // 60)
    if mins < 0:
        late = -mins
        if late < 60:
            return f"{late}m late"
        if late < 24 * 60:
            return f"{late // 60}h late"
        return f"{late // (24 * 60)}d late"
    clock = due.strftime("%-I:%M %p").lower()
    if due.date() == now.date():
        return clock
    if due.date() == (now + timedelta(days=1)).date():
        return f"tomorrow {clock}" if with_day else clock
    if delta.days < 7:
        return f"{due.strftime('%a')} {clock}"
    return due.strftime("%-d %b")


def urgency(due, now):
    left = timetable.elapsed(now, due)
    if left < timedelta(0):
        return "late"
    return "soon" if left < timedelta(hours=48) else ""


def gap_text(minutes):
    if minutes < 1:
        return "starting now"
    if minutes < 60:
        return f"in {minutes} min"
    hours, rest = divmod(minutes, 60)
    if hours < 24:
        return f"in {hours}h {rest:02d}m" if rest else f"in {hours}h"
    return f"in {hours // 24}d {hours % 24}h"


def monday_of(day):
    return day - timedelta(days=day.weekday())


# ------------------------------------------------------------------ pieces

DARK_CSS = r"""
@media (prefers-color-scheme:dark){
  :root{
    --bg:#101315; --card:#171B1E; --sunk:#1D2225;
    --ink:#E9EDEE; --ink2:#B4BDC1; --mut:#89949A;
    --line:#262C30; --hair:#1F2528; --past:#3B4448;
    --live:#43C9AE; --live-bg:#16302C;
    --due:#E0A458; --late:#E8737C;
    --c0:#7FAEFF; --c0b:#182234; --c1:#C6A0F0; --c1b:#251C33;
    --c2:#F291BF; --c2b:#331B27; --c3:#96D177; --c3b:#1B2A18;
    --c4:#5CC8D2; --c4b:#132A2C; --c5:#DDA771; --c5b:#2C2117;
    --c6:#9AA6EA; --c6b:#1C1F33;
    --shadow:0 1px 2px rgba(0,0,0,.4), 0 6px 18px -6px rgba(0,0,0,.5);
  }
}
"""


def hero(schedule, now, tz, colours, walk_minutes=0):
    """The largest element: what happens next, and how long you have."""
    current, nxt = timetable.current_and_next(schedule, now, tz)
    meetings = timetable.meetings_on(schedule, now.date(), tz)
    bar = ""
    if meetings:
        first = meetings[0].start
        last = meetings[-1].end
        total = (last - first).total_seconds()
        # Only while the teaching day is actually running. A bar pinned at
        # 100% all evening says nothing, and one at 0% all morning says less.
        if total > 0 and first <= now <= last:
            pct = max(0, min(100, ((now - first).total_seconds() / total) * 100))
            bar = f'<div class="prog"><i style="width:{pct:.0f}%"></i></div>'

    if current is not None:
        left = int((current.end - now).total_seconds() // 60)
        return f"""<div class="hero">
  <div class="k">Happening now</div>
  <div class="row"><span class="code">{esc(current.code)}</span>
    <span class="cd n">{left} min left</span></div>
  <div class="ttl">{esc(current.course.get('title', ''))}</div>
  <div class="meta">{esc(current.course.get('room', ''))} &nbsp;&mdash;&nbsp; ends {current.end.strftime('%-I:%M %p').lower()}</div>
  {bar}
</div>"""
    if nxt is not None:
        when = nxt.start.strftime("%-I:%M %p").lower()
        day_word = {0: "today", 1: "tomorrow"}.get((nxt.day - now.date()).days, nxt.start.strftime("%A"))
        leave = ""
        if walk_minutes and nxt.day == now.date():
            depart = nxt.start - timedelta(minutes=walk_minutes)
            if depart > now:
                leave = (f'<div class="leave">Leave by '
                         f'{depart.strftime("%-I:%M %p").lower()}</div>')
        bar = leave + bar
        # On a holiday the next class is days off, and nothing else on a phone
        # says why today is empty.
        reason = None if nxt.day == now.date() else timetable.no_class_reason(schedule, now.date())
        kicker = f"{esc(reason)} &middot; next up" if reason else "Next up"
        return f"""<div class="hero">
  <div class="k">{kicker}</div>
  <div class="row"><span class="code">{esc(nxt.code)}</span>
    <span class="cd n">{esc(gap_text(nxt.minutes_until(now)))}</span></div>
  <div class="ttl">{esc(nxt.course.get('title', ''))}</div>
  <div class="meta">{esc(nxt.course.get('room', ''))} &nbsp;&mdash;&nbsp; {esc(day_word)} at {esc(when)}</div>
  {bar}
</div>"""
    reason = timetable.no_class_reason(schedule, now.date()) or "No more classes today"
    return f"""<div class="hero idle">
  <div class="k">Today</div>
  <div class="row"><span class="code">{esc(reason)}</span></div>
</div>"""


def day_chips(schedule, monday, tz, now, workload, focus_day=None, shown=None):
    """The week as tappable days, each showing how much is owed. A tapped day
    is marked. On a phone they pick the day its timetable shows, and `shown`
    (that day) is marked there even when no chip was tapped."""
    out = []
    for offset in range(7):
        day = monday + timedelta(days=offset)
        total, done = workload.get(day.isoformat()) or (0, 0)
        load = total - done
        classes = ["chip"]
        if day == now.date():
            classes.append("today")
        elif not load and (timetable.no_class_reason(schedule, day) or day.weekday() >= 5):
            # Greying a Saturday that has two things due would be a lie.
            classes.append("off")
        if day == focus_day:
            classes.append("focus")
        if day == shown:
            classes.append("pick")
        pips = "".join("<i></i>" for _ in range(min(load, 3)))
        out.append(f'<a class="{" ".join(classes)}" href="/?day={day.isoformat()}">'
                   f'<span class="w">{day.strftime("%a")}</span>'
                   f'<span class="n">{day.day}</span>'
                   f'<span class="ld">{pips}</span></a>')
    return f'<div class="days">{"".join(out)}</div>'


def grid_bounds(schedule, monday, tz):
    """Fit the grid to the week actually shown.

    A fixed 8-to-5 grid is mostly empty space; on a week whose first class is at
    12:25 the reader scans four blank hours before reaching anything.
    """
    starts, ends = [], []
    for offset in range(5):
        for meeting in timetable.meetings_on(schedule, monday + timedelta(days=offset), tz):
            starts.append(meeting.start.hour * 60 + meeting.start.minute)
            ends.append(meeting.end.hour * 60 + meeting.end.minute)
    if not starts:
        return GRID_START_MIN, GRID_END_MIN
    low = (min(starts) // 60) * 60
    high = -(-max(ends) // 60) * 60
    if high - low < 4 * 60:                 # keep it from looking like a sliver
        high = low + 4 * 60
    return low, high


def _row(minutes, start_min):
    return int((minutes - start_min) // SLOT) + 1


def week_grid(schedule, monday, tz, colours, now):
    low, high = grid_bounds(schedule, monday, tz)
    days = [monday + timedelta(days=i) for i in range(5)]
    head = ["<div></div>"]
    for day in days:
        cls = "t0" if day == now.date() else ""
        head.append(f'<div class="{cls}">{day.strftime("%a")}<b>{day.day}</b></div>')

    cells = []
    for hour in range(low // 60, high // 60):
        row = _row(hour * 60, low)
        label = datetime(2000, 1, 1, hour).strftime("%-I")
        cells.append(f'<div class="hr" style="grid-row:{row}/span 4">{label}</div>')
        for col in range(2, 7):
            cells.append(f'<div class="cl" style="grid-row:{row}/span 4;grid-column:{col}"></div>')

    for index, day in enumerate(days):
        for meeting in timetable.meetings_on(schedule, day, tz):
            start = meeting.start.hour * 60 + meeting.start.minute
            finish = meeting.end.hour * 60 + meeting.end.minute
            row = max(1, _row(start, low))
            span = max(2, _row(finish, low) - _row(start, low))
            pair = colours.get(meeting.code, ("var(--mut)", "var(--sunk)"))
            gone = " gone" if meeting.end < now else ""
            cells.append(
                f'<div class="blk{gone}" style="grid-row:{row}/span {span};'
                f'grid-column:{index + 2};color:{pair[0]};--bl:{pair[1]}">'
                f'<div class="c">{esc(meeting.code)}</div>'
                f'<div class="r">{esc(meeting.course.get("room", ""))}</div></div>')

    if monday <= now.date() <= monday + timedelta(days=4):
        minutes = now.hour * 60 + now.minute
        if low <= minutes <= high:
            cells.append(f'<div class="nb" style="grid-row:{_row(minutes, low)}">'
                         f'<span class="n">{now.strftime("%-I:%M")}</span></div>')

    rows = (high - low) // SLOT
    return (f'<div class="tt"><div class="tth">{"".join(head)}</div>'
            f'<div class="ttg" style="grid-template-rows:repeat({rows},15px)">'
            f'{"".join(cells)}</div></div>')


def shown_day(schedule, now, tz, week=None, lookahead=7):
    """The day the phone's timetable opens on when no chip was tapped: today
    while it has a class still to come, else the next day that has one. So
    late on a Tuesday it is Wednesday, and on a Saturday it is Monday, rather
    than a day of classes already over. A week other than this one (a tap on
    the term strip) opens on its first day of classes."""
    today = now.date()
    if week is not None and week != monday_of(today):
        return next((week + timedelta(days=i) for i in range(7)
                     if timetable.meetings_on(schedule, week + timedelta(days=i), tz)), week)
    if any(m.end > now for m in timetable.meetings_on(schedule, today, tz)):
        return today
    for offset in range(1, lookahead + 1):
        if timetable.meetings_on(schedule, today + timedelta(days=offset), tz):
            return today + timedelta(days=offset)
    return today


def day_header(schedule, day, tz, now):
    """"Tomorrow", arrows a day either way and a button for today, then
    "Wed 30 Sep · 2 classes" on a line of its own: beside the arrows it
    wrapped on every phone."""
    today = now.date()
    delta = (day - today).days
    title = {0: "Today", 1: "Tomorrow", -1: "Yesterday"}.get(delta, day.strftime("%A"))
    date_text = day.strftime("%a %-d %b") if -1 <= delta <= 1 else day.strftime("%-d %b")
    reason = timetable.no_class_reason(schedule, day)
    count = len(timetable.meetings_on(schedule, day, tz))
    if count:
        date_text += f" &middot; {count} class{'' if count == 1 else 'es'}"
    elif reason:
        date_text += f" &middot; {esc(reason)}"
    before, after = (day - timedelta(days=1)).isoformat(), (day + timedelta(days=1)).isoformat()
    # Today, even when the board opens on tomorrow: late in the evening the
    # page shows Wednesday, and this is the way back to Tuesday.
    nav = (f'<span class="nav"><a href="/?day={before}" aria-label="Previous day">&#8592;</a>'
           f'<a href="/?day={today.isoformat()}" class="{"on" if delta == 0 else ""}">Today</a>'
           f'<a href="/?day={after}" aria-label="Next day">&#8594;</a></span>')
    return (f'<div class="ch dy"><h2>{title}</h2>{nav}</div>'
            f'<div class="dsub">{date_text}</div>')


def day_list(schedule, day, tz, colours, now):
    """One day's classes: the phone's form of the timetable, a different shape
    rather than a squeezed grid. It used to be the whole week, which on a phone
    ran to 1,400 px, mostly classes already over, before Due was reached."""
    rows = []
    for meeting in timetable.meetings_on(schedule, day, tz):
        pair = colours.get(meeting.code, ("var(--mut)", "var(--sunk)"))
        state = meeting.status(now)
        cls = " gone" if state == "past" else ""
        live = "<em>now</em>" if state == "current" else ""
        prep = ""
        # A lab can file its prep under the lecture's site ("site_course"):
        # CS 2000's site lists the labs, but on lab days only CS 2001 meets.
        site = meeting.course.get("site_course") or meeting.code
        for entry in coursesite.entries_for(day, site):
            if entry["kind"] in ("class", "lab") and safe_url(entry.get("url")):
                prep = f'<div class="p">{link(esc(entry.get("label")), entry["url"])}</div>'
                break
        who = meeting.course.get("instructor")
        rows.append(
            f'<div class="ev{cls}" style="color:{pair[0]}">'
            f'<div class="t" style="color:var(--ink)">{meeting.start.strftime("%-I:%M")}'
            f'<small>{meeting.end.strftime("%-I:%M %p").lower()}</small></div>'
            f'<div class="b"><div class="c">{esc(meeting.code)}{live}</div>'
            f'<div class="r">{esc(meeting.course.get("room", ""))}</div>'
            + (f'<div class="i">{esc(who)}</div>' if who else "")
            + f'{prep}</div></div>')
    if not rows:
        return '<div class="empty">No classes</div>'
    return "".join(rows)


def term_progress(schedule, workload, today):
    """Progress through a bounded thing. Replaces the heat strip, which read as
    decoration: a week you cannot name is not information."""
    start, end = schedule.get("term_start"), schedule.get("term_end")
    if not (start and end):
        return ""
    first = monday_of(date.fromisoformat(start))
    last = date.fromisoformat(end)
    here = monday_of(today)
    weeks, cursor, index, current_no = [], first, 1, 1
    while cursor <= last and index <= 24:
        if cursor < here:
            cls, label = "tw p", ""
        elif cursor == here:
            cls, label = "tw c", f"<i>{index}</i>"
            current_no = index
        else:
            cls, label = "tw", ""
        if index % 4 == 0 and cursor != here:
            label = f"<i>{index}</i>"
        weeks.append(f'<a class="{cls}" href="/?week={cursor.isoformat()}" '
                     f'title="Week {index}">{label}</a>')
        cursor += timedelta(days=7)
        index += 1
    total = sum(v[0] for v in workload.values())
    finished = sum(v[1] for v in workload.values())
    exam_text, exam_end = "", None
    if schedule.get("exam_start") and schedule.get("exam_end"):
        a = date.fromisoformat(schedule["exam_start"])
        b = exam_end = date.fromisoformat(schedule["exam_end"])
        exam_text = (f"Exams {a.day}&ndash;{b.day} {b.strftime('%B')}" if a.month == b.month
                     else f"Exams {a.strftime('%-d %B')} &ndash; {b.strftime('%-d %B')}")
    # Only the teaching weeks have a week number and days left. Outside them the
    # line used to read "week 1 of 14" with a negative count, which is worse
    # than saying nothing.
    term, done = esc(schedule.get('term', 'Term')), f"{finished} of {total} done"
    begins = date.fromisoformat(start)
    if today < begins:
        to_go = (begins - today).days
        headline = f"{term} &mdash; starts {begins.strftime('%-d %B')}"
        detail = f"{to_go} day{'' if to_go == 1 else 's'} to go"
    elif today <= last:
        left = (last - today).days
        headline = f"{term} &mdash; week {current_no} of {index - 1}"
        detail = (f"{done} &nbsp;&middot;&nbsp; "
                  + ("last day of classes" if left == 0 else f"{left} day{'' if left == 1 else 's'} left"))
    elif exam_end and today <= exam_end:
        headline, detail = f"{term} &mdash; final exams", done
    else:
        headline, detail = f"{term} &mdash; over", done
    return f"""<div class="term rv d5">
  <div class="top"><b>{headline}</b>
    <span class="n">{detail}</span></div>
  <div class="tbar">{"".join(weeks)}</div>
  <div class="lg"><span>Classes end {last.strftime('%-d %B')}</span>
    <span>{exam_text}</span></div>
</div>"""


# ------------------------------------------------------------------- lists

def _group(due_local, now):
    # Past work gets a heading of its own. Named by weekday, last Monday's
    # overdue item read "Monday", and next Sunday's merged into yesterday's.
    if timetable.elapsed(now, due_local) < timedelta(0):
        return "Overdue"
    if due_local.date() == now.date():
        return "Today"
    if due_local.date() == (now + timedelta(days=1)).date():
        return "Tomorrow"
    if (due_local.date() - now.date()).days < 7:
        return due_local.strftime("%A")
    return due_local.strftime("%A %-d %B")


def render_tasks(rows, now, tz, limit=16, colours=None, horizon_days=10, links=None):
    """Only the near horizon. A month of work in one column is a wall, not a
    list, and it buries everything below it. What is beyond the horizon is
    counted, not enumerated.

    `links` are lecture mentions matched to Canvas items (lectures.py): those
    rows get an "also said in class" tag, and what was said under them.

    The cap is applied after the horizon, and whatever it holds back is
    counted. Capped first, a pile of overdue rows filled the column and pushed
    tonight's deadline off it without a word. When there is too much, the
    oldest overdue rows are the ones folded away, never what is still to come."""
    out, heading = [], None
    cutoff = now + timedelta(days=horizon_days)
    late, ahead, beyond = [], [], 0
    for row in rows:
        due = parse_utc(row["due_utc"])
        if due is None:
            continue
        local = due.astimezone(tz)
        if local > cutoff:
            beyond += 1
        elif timetable.elapsed(now, local) < timedelta(0):
            late.append((row, local))
        else:
            ahead.append((row, local))
    shown_late = late if len(late) + len(ahead) <= limit else late[len(late) - min(len(late), limit // 4):]
    shown_ahead = ahead[:max(limit - len(shown_late), 0)]
    hidden_late, hidden_ahead = len(late) - len(shown_late), len(ahead) - len(shown_ahead)
    for row, local in shown_late + shown_ahead:
        group = _group(local, now)
        if group != heading:
            heading = group
            cls = " late" if group == "Overdue" else ""
            out.append(f'<div class="grp{cls}">{esc(group)}</div>')
        kind = row["kind"]
        said = lectures.said_in_class(row, links or {})
        heard = ""
        # The kind goes on the meta line, not after the title: there it wrapped
        # onto a line of its own ("said in / class") under a long title.
        if said:
            quote = " / ".join(f"{lectures.which(s)} ({s['date']}): {s['what']} (“{s['quote']}”)" for s in said)
            label = kind if kind == lectures.KIND else "also said in class"
            kind_html = f'<span class="kd" title="{esc(quote)}">{esc(label)}</span>'
            # A line of its own as well as the tooltip: the phone is the main
            # device, and a phone can't hover.
            heard = "".join(f'<div class="q">“{esc(s["quote"] or s["what"])}” &middot; {esc(lectures.which(s))}</div>'
                            for s in said[:2])
        else:
            kind_html = f'<span class="kd">{esc(kind)}</span>' if kind not in ("assignment", "task") else ""
        # Every heading but Overdue already names the day, so the clock is enough.
        at = due_label(local, now) if group == "Overdue" else local.strftime("%-I:%M %p").lower()
        title = link(esc(row["title"]), row["url"])
        mine = row["source"] == "local"
        out.append(
            f'<div class="it {urgency(local, now)}{" local" if mine else ""}"><div>'
            f'<div class="w">{title}</div>'
            f'<div class="m"><span class="at">{esc(at)}</span>'
            f'{dot(row["course"], colours)}<span>{esc(row["course"])}</span>{kind_html}</div>{heard}</div>'
            + (delete_button(row["id"], "due") if mine else "")
            + tick_button(row["id"], "due") + '</div>')
    more = []
    if hidden_late:
        more.append(f"{hidden_late} more overdue")
    if hidden_ahead:
        more.append(f"{hidden_ahead} more in the next {horizon_days} days")
    if beyond:
        more.append(f"{beyond} further out" if more else
                    f"{beyond} more piece{'' if beyond == 1 else 's'} of work further out")
    if more:
        out.append(f'<div class="more">{" &middot; ".join(more)}</div>')
    return "".join(out)


# Where each form comes back to. A POST ends in a redirect, and to the top
# of the page every tick meant scrolling back down to the list on a phone.
BACK = ("due", "mine", "finished")


def _back(where):
    return f'<input type="hidden" name="back" value="{where}">'


def tick_button(item_id, where, undo=False):
    return (f'<form method="post" action="/done">'
            f'<input type="hidden" name="id" value="{esc(item_id)}">{_back(where)}'
            + ('<input type="hidden" name="undo" value="1">'
               '<button class="tick" type="submit" aria-label="Reopen">&#8630;</button>' if undo else
               '<button class="tick" type="submit" aria-label="Mark done">&#10003;</button>')
            + '</form>')


def delete_button(item_id, where):
    return (f'<form method="post" action="/delete">'
            f'<input type="hidden" name="id" value="{esc(item_id)}">{_back(where)}'
            f'<button class="del" type="submit" aria-label="Delete">&times;</button></form>')


def render_personal(rows, now, tz):
    """Undated notes he added. Dated ones live in Due with the rest of the work,
    because a thing with a deadline belongs next to the other things with
    deadlines regardless of who typed it in."""
    out = []
    for row in rows or []:
        if row["due_utc"]:
            continue
        out.append(
            f'<div class="it local"><div><div class="w">{esc(row["title"])}</div></div>'
            f'{delete_button(row["id"], "mine")}{tick_button(row["id"], "mine")}</div>')
    out.append(
        '<form class="addf" method="post" action="/add">'
        f'{_back("mine")}'
        '<input type="text" name="title" placeholder="Add something of your own" '
        'aria-label="What to add" maxlength="200" required>'
        '<input type="date" name="due" aria-label="Due date (optional)" title="Due date (optional)">'
        '<button type="submit">Add</button></form>')
    return "".join(out)


def render_exams(schedule, now, tz):
    """Final exam times, once they exist.

    Canvas has no exam schedule and the registrar publishes it partway through
    the term, so this stays empty until the dates are put into schedule.json
    under "exams": [{course, date, start, end, room}].
    """
    rows = schedule.get("exams") or []
    if not rows:
        return ""
    out = []
    for row in sorted(rows, key=lambda r: (str(r.get("date") or ""), str(r.get("start") or ""))):
        try:
            day = date.fromisoformat(row["date"])
        except (KeyError, TypeError, ValueError):
            continue
        when = day.strftime("%a %-d %B")
        # Only the parts that exist. .strip("&ndash;") strips those characters,
        # not that string, so an end time of "noon" came out as "noo".
        clock = "&ndash;".join(esc(part) for part in (row.get("start"), row.get("end")) if part)
        days_off = (day - now.date()).days
        soon = " soon" if 0 <= days_off <= 14 else ""
        out.append(f'<div class="it{soon}"><div>'
                   f'<div class="w">{esc(row.get("course", ""))} '
                   f'<span class="kd">{esc(row.get("room", ""))}</span></div>'
                   f'<div class="m"><span class="at">{esc(when)} {clock}</span></div>'
                   f'</div><div></div></div>')
    return "".join(out)


def render_sources(rows):
    """Ages, so a source that has quietly stopped is visible rather than implied."""
    parts = []
    for row in rows or []:
        cls = "s old" if row["stale"] else "s"
        parts.append(f'<span class="{cls}"><b>{esc(row["name"])}</b> {esc(row["label"])}</span>')
    return f'<span class="srcs">{"".join(parts)}</span>'


def render_completed(rows, now, tz, limit=8, colours=None, pending=None):
    """`pending`: ticks that reached only this board because Canvas didn't
    answer. They say so until a sync gets them through, or the Canvas app
    would disagree with the board and nothing would explain why."""
    out = []
    for row in (rows or [])[:limit]:
        due = parse_utc(row["due_utc"])
        when = due.astimezone(tz).strftime("%-d %b") if due else ""
        # On the meta line: inside the struck-through title it was struck
        # through too, which read as "no longer waiting".
        waiting = '<span class="kd wait">not in Canvas yet</span>' if row["id"] in (pending or ()) else ""
        out.append(
            f'<div class="it done"><div>'
            f'<div class="w">{esc(row["title"])}</div>'
            f'<div class="m"><span class="at">{esc(when)}</span>'
            f'{dot(row["course"], colours)}<span>{esc(row["course"])}</span>{waiting}</div></div>'
            f'{tick_button(row["id"], "finished", undo=True)}</div>')
    return "".join(out)


MEAL_DISHES = 6


def hall_hours(spans, day, now):
    """"open until 8:30 pm", or when it next opens. The hall's own hours, the
    only times the API has: which meal is on is the board's guess."""
    def clock(moment):
        return moment.strftime("%-I:%M %p").lower()
    for start, end in spans or []:
        if day != now.date():
            return f"opens {clock(start)}"
        if start <= now < end:
            return f"open until {clock(end)}"
        if now < start:
            return f"opens {clock(start)}"
    return ""


def render_meals(data, now, settings=None, want=None):
    """The dining hall's meal: the one on now, or the next, with the day's
    other meals a tap away.

    Only the stations that differ from other days are spelled out. The rest
    (the salad bar, the pizza, the yogurt) are the same every day, and listed
    in full they were most of a long card."""
    settings = settings or {}
    if not (data or {}).get("days"):
        return ""
    hall = settings.get("name") or "the dining hall"
    pick = dining.current(data, now, settings, want)
    if pick is None:
        return card("Dining", f'<div class="empty">No menu from {esc(hall)} for the days ahead yet.</div>',
                    ident="meals")
    day, meal = pick["day"], pick["meal"]
    ahead = (day - now.date()).days
    heading = esc(meal["name"]) + {0: "", 1: " tomorrow"}.get(ahead, f" {day.strftime('%A')}")
    tabs = ""
    if len(pick["meals"]) > 1:
        tabs = '<div class="nav mn">' + "".join(
            f'<a href="/?meal={urllib.parse.quote(m["slug"])}#meals" class="{"on" if m is meal else ""}">'
            f'{esc(m["name"])}</a>' for m in pick["meals"]) + '</div>'
    marks = settings.get("marks") or {}
    usual = dining.usual(data, day, meal)
    # The dot is held to the dish before it: free to wrap, it began a line.
    used, rows, between = set(), [], '&nbsp;<span class="x">&middot;</span> '
    for station in meal["stations"]:
        if station["name"] in usual:
            continue
        dishes = []
        for item in station["items"][:MEAL_DISHES]:
            text = esc(item["name"])
            tag = next((t for t in marks if marks[t] and t in item["tags"]), None)
            if tag:
                used.add(marks[tag])
                text += f'<i class="mk" title="{esc(tag)}">{esc(marks[tag])}</i>'
            dishes.append(text)
        if len(station["items"]) > MEAL_DISHES:
            dishes.append(f'<span class="x">{len(station["items"]) - MEAL_DISHES} more</span>')
        rows.append(f'<div class="st"><div class="sn">{esc(station["name"])}</div>'
                    f'<div class="sd">{between.join(dishes)}</div></div>')
    notes = []
    if usual:
        notes.append("As usual: " + ", ".join(esc(s["name"]) for s in meal["stations"] if s["name"] in usual))
    legend = " &middot; ".join(f'<i class="mk">{esc(marks[tag])}</i> {esc(tag.lower())}'
                               for tag in marks if marks[tag] in used)
    tail = " &middot; ".join(part for part in (legend, link(f"{esc(hall)} menu", settings.get("url"))) if part)
    notes.append(tail)
    foot = "".join(f'<div class="more mf">{note}</div>' for note in notes if note)
    return card(heading, f'{tabs}<div class="sts">{"".join(rows)}</div>{foot}',
                sub=esc(hall_hours(pick["spans"], day, now)), ident="meals")


def render_announcements(rows, now, tz, limit=4):
    out = []
    for row in rows[:limit]:
        posted = parse_utc(row["due_utc"])
        when = posted.astimezone(tz).strftime("%-d %b") if posted else ""
        title = link(esc(row["title"]), row["url"])
        out.append(f'<div class="li"><div class="h">{title}</div>'
                   f'<div class="m">{esc(row["course"])} &middot; {esc(when)}</div></div>')
    return "".join(out)


def trim_subject(subject, course):
    """Canvas mails arrive as "<subject>: <full course name>", so every row ends
    in "CS2000 17144 Introduction to Program Design SEC 09 Fall 2026 [OAK-1-TR]"
    when the course is already named underneath. Drop the repetition."""
    if ": " not in subject:
        return subject
    head, _, tail = subject.rpartition(": ")
    key = re.sub(r"[^A-Z0-9]", "", (course or "").upper())
    blob = re.sub(r"[^A-Z0-9]", "", tail.upper())
    if key and key in blob and len(head) > 8:
        return head
    return subject


def render_mail(rows, now, tz, limit=5, colours=None):
    out = []
    for row in rows[:limit]:
        received = parse_utc(row["due_utc"])
        when = received.astimezone(tz).strftime("%-d %b") if received else ""
        title = link(esc(trim_subject(row["title"], row["course"])), row["url"])
        state = "read" if row["done"] else "unread"
        out.append(f'<div class="li {state}"><div class="h">{title}</div>'
                   f'<div class="m">{dot(row["course"], colours)}{esc(row["course"])}'
                   f' &middot; {esc(when)}</div></div>')
    return "".join(out)


def render_grades(rows, colours=None):
    out = []
    for row in rows or []:
        score = row.get("score")
        value = f"{score:g}%" if isinstance(score, (int, float)) else "&mdash;"
        letter = f'<span class="g">{esc(row.get("grade"))}</span>' if row.get("grade") else ""
        out.append(f'<div class="gr"><div class="m">{dot(row.get("course"), colours)}'
                   f'&nbsp;{esc(row.get("course"))}</div>'
                   f'<div class="v">{value}{letter}</div></div>')
    return "".join(out)


def render_changed(rows, now, tz, limit=5):
    out = []
    for row in (rows or [])[:limit]:
        due = parse_utc(row["due_utc"])
        when = due_label(due.astimezone(tz), now, with_day=True) if due else "no date"
        if row["is_new"]:
            tag = '<span class="tg">New</span>'
        else:
            # The old date as a date: relative to now, a deadline moved from
            # yesterday read "Moved (was 1d late)".
            prev = parse_utc(row["prev_due_utc"])
            was = f' (was {prev.astimezone(tz).strftime("%a %-d %b")})' if prev else ""
            tag = f'<span class="tg mv">Moved{esc(was)}</span>'
        out.append(f'<div class="r">{tag}{esc(row["title"])} &mdash; {esc(when)}</div>')
    return "".join(out)


def render_appointments(rows, now, tz, limit=6, colours=None):
    """Calendar events. No day headings here, so every label carries its day.
    All-day events are stored at ALL_DAY_TIME on their day (ics.py), which
    keeps them listed until that day is over."""
    out = []
    for row in (rows or [])[:limit]:
        when = parse_utc(row["due_utc"])
        if not when:
            continue
        local = when.astimezone(tz)
        if local.time() == ALL_DAY_TIME:
            label = f"{day_word(local, now)}, all day"
        else:
            label = due_label(local, now, with_day=True)
        # One run of text that wraps, not three flex items: side by side, the
        # time and the place squeezed each other into two ragged columns.
        where = " &middot; ".join(esc(part) for part in (row["course"], row["body"]) if part)
        out.append(f'<div class="li"><div class="h">{esc(row["title"])}</div>'
                   f'<div class="m"><span><span class="at">{esc(label)}</span>'
                   f'{" &middot; " + where if where else ""}</span></div></div>')
    return "".join(out)


# ------------------------------------------------------------------- shell

# The brand dot on the page ground, inline so the icon costs no request and
# /favicon.ico stops 404ing on every load.
ICON = ("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'%3E"
        "%3Crect width='32' height='32' rx='8' fill='%2316182A'/%3E"
        "%3Ccircle cx='16' cy='16' r='6' fill='%235FB3A1'/%3E%3C/svg%3E")


# The page reloads itself every `refresh` seconds, but not mid-typing:
# a plain meta refresh wiped a half-typed "Add something" and put the phone's
# keyboard away mid-word. It also reloads at once when the page comes back into
# view after long enough away, so the phone never opens on an hour-old board.
# A day or week browsed to (?day=, ?week=) goes back to the board's own
# view after ten minutes instead: reloaded as is, the phone's home-screen app,
# which reopens on its last page, kept showing a Thursday tapped days before.
# Without script, the meta refresh in <noscript> still does the job.
RELOAD_JS = """<script>(function(){var every=%d*1000,t0=Date.now(),away=location.search?600000:0;
function busy(){var a=document.activeElement;if(a&&/^(INPUT|TEXTAREA|SELECT)$/.test(a.tagName))return true;
var f=document.querySelectorAll('input[type=text],input[type=date],input[type=password]');
for(var i=0;i<f.length;i++)if(f[i].value)return true;return false}
function tick(){var gone=Date.now()-t0;if(document.hidden||busy())return;
if(away){if(gone>=away)location.replace('/')}else if(gone>=every)location.reload()}
setInterval(tick,5000);document.addEventListener('visibilitychange',tick)})();</script>"""


def _shell(title, inner, refresh=None, theme="light"):
    meta = (f'<noscript><meta http-equiv="refresh" content="{int(refresh)}"></noscript>'
            + RELOAD_JS % int(refresh)) if refresh else ""
    extra_css = DARK_CSS if theme == "auto" else ""
    scheme = "light dark" if theme == "auto" else "light"
    # The phone's status bar follows the page into dark mode too.
    dark_bar = ('<meta name="theme-color" media="(prefers-color-scheme: dark)" content="#101315">'
                if theme == "auto" else "")
    return f"""<!DOCTYPE html>
<html lang="en"><head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="color-scheme" content="{scheme}">
{dark_bar}<meta name="theme-color" content="#F3F4F6">
<meta name="apple-mobile-web-app-capable" content="yes">
<meta name="mobile-web-app-capable" content="yes">
<meta name="apple-mobile-web-app-status-bar-style" content="default">
<meta name="apple-mobile-web-app-title" content="schoolboard">
<link rel="manifest" href="/manifest.webmanifest">
<link rel="icon" href="{ICON}">
{meta}
<title>{esc(title)}</title>
<style>{CSS}{extra_css}</style>
</head><body><div class="wrap">
{inner}
</div></body></html>"""


def login_page(error=None, retry_after=None):
    if retry_after:
        message = (f'<div class="err">Too many attempts. Try again in '
                   f'{int(retry_after // 60) + 1} min.</div>')
        form = ""
    else:
        message = f'<div class="err">{esc(error)}</div>' if error else ""
        form = ('<form method="post" action="/login">'
                '<input type="password" name="password" placeholder="Password" autofocus '
                'autocomplete="current-password" aria-label="Password">'
                '<button type="submit">Sign in</button></form>')
    return _shell("schoolboard — Sign in",
                  f'<div class="gate rv"><div class="card">'
                  f'<h1><span class="pip"></span> schoolboard</h1>'
                  f'<p>Classes, coursework and course mail.</p>{message}{form}</div></div>')


def card(heading, content, sub="", extra="", cls="", ident=""):
    if not content.strip():
        return ""
    right = extra or (f'<span class="sub">{sub}</span>' if sub else "")
    anchor = f' id="{ident}"' if ident else ""
    return (f'<section class="card {cls}"{anchor}><div class="ch"><h2>{heading}</h2>{right}</div>'
            f'{content}</section>')


def page(schedule, now, tz, tasks, anns, sync_note, canvas_ready, refresh=60, mails="",
         grades="", changed="", appts="", week=None, workload=None, completed="",
         focus_day=None, personal="", sources="", walk_minutes=0, theme="light", sign_out=False,
         meals=""):
    """`sign_out` on the public listener, the only one with a session to end."""
    colours = colour_map(schedule)
    workload = workload or {}
    monday = week or monday_of(focus_day or now.date())
    on_now = monday == monday_of(now.date())

    prev_week = (monday - timedelta(days=7)).isoformat()
    next_week = (monday + timedelta(days=7)).isoformat()
    nav = (f'<span class="nav"><a href="/?week={prev_week}" aria-label="Previous week">&#8592;</a>'
           f'<a href="/" class="{"on" if on_now else ""}">This week</a>'
           f'<a href="/?week={next_week}" aria-label="Next week">&#8594;</a></span>')
    span = (f'{monday.strftime("%-d %b")} &ndash; '
            f'{(monday + timedelta(days=4)).strftime("%-d %b")}')

    # The note goes above the list, not in place of it: the student's own work and
    # deadlines said in class only ever appear here, and with no token they
    # used to vanish with no trace anywhere on the page.
    work = "" if canvas_ready else (
        '<div class="note">Canvas isn\'t connected, so nothing here knows about your '
        'assignments. Create a token at <b>Canvas &rarr; Account &rarr; Settings &rarr; '
        'New Access Token</b>, then run <code>schoolboard connect</code></div>')
    if tasks.strip():
        work += tasks
    elif canvas_ready:
        work = '<div class="empty">Nothing due in the next stretch. Enjoy it.</div>'
    changed_block = f'<div class="chg">{changed}</div>' if changed.strip() else ""
    mine = card("Mine", personal, cls="rv d4", ident="mine")
    finished = card("Finished", completed, cls="rv d5 fin", ident="finished")

    side = "".join([
        card("Exams", render_exams(schedule, now, tz)),
        meals,
        card("Calendar", appts),
        card("Course mail", mails),
        card("Announcements", anns),
        card("Grades", grades),
    ])

    # The phone shows one day of the timetable: the one tapped, or else the one
    # worth looking at now. The grid (wider screens) shows the week either way.
    shown = focus_day or shown_day(schedule, now, tz, week)
    return _shell(f"{now.strftime('%A')} — schoolboard", f"""<div class="bar rv">
  <span class="brand"><span class="pip"></span> schoolboard</span>
  <span class="stamp"><b><span class="dlong">{now.strftime('%A %-d %B')}</span><span class="ds">{now.strftime('%a %-d %b')}</span></b> &nbsp; <span class="n">{now.strftime('%-I:%M %p').lower()}</span></span>
</div>

<div class="rv d1">{hero(schedule, now, tz, colours, walk_minutes)}</div>
<div class="rv d2">{day_chips(schedule, monday, tz, now, workload, focus_day, shown)}</div>

<div class="cols">
  <div class="main">
    <section class="card rv d3">
      <div class="ch wk"><h2>{span}</h2>{nav}</div>
      {day_header(schedule, shown, tz, now)}
      {week_grid(schedule, monday, tz, colours, now)}
      <div class="dl">{day_list(schedule, shown, tz, colours, now)}</div>
    </section>
    <section class="card rv d4" id="due">
      <div class="ch"><h2>Due</h2></div>
      {changed_block}{work}
    </section>
    {mine}
    {finished}
  </div>
  <div class="side rv d4">{side}</div>
</div>

{term_progress(schedule, workload, now.date())}

<footer>{sources or f'<span>{esc(sync_note)}</span>'}<span>{'<a href="/logout">Sign out</a> &middot; ' if sign_out else ''}{esc(now.strftime('%Z'))}</span></footer>""",
                  refresh=refresh, theme=theme)
