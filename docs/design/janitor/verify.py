"""Local verification for the slowed-down Void janitor preview.

Real wall-clock time, Chrome via Playwright, 900 x 600.
"""

from pathlib import Path

from PIL import Image
from playwright.sync_api import sync_playwright

HERE = Path(__file__).parent
URL = (HERE / "preview.html").resolve().as_uri()
CHROME = r"C:\Program Files\Google\Chrome\Application\chrome.exe"
PALETTE = {
    (0, 0, 0),
    (255, 255, 255),
    (184, 184, 184),
    (255, 92, 138),
    (61, 61, 61),
}


def wait_until(page, target_ms):
    now = page.evaluate("performance.now()")
    if target_ms > now:
        page.wait_for_timeout(target_ms - now)


def state(page):
    return page.evaluate(
        """
        (() => {
          const q = (s) => document.querySelector(s);
          const jan = q('.janitor');
          const r = jan.getBoundingClientRect();
          const cs = (s) => getComputedStyle(q(s));
          const path = document.getAnimations().find((a) => a.animationName === 'janitorPath');
          return {
            t: Math.round(performance.now()),
            pathTime: path && typeof path.currentTime === 'number' ? Math.round(path.currentTime) : null,
            janLeft: Math.round(r.left * 100) / 100,
            janWidth: r.width,
            janHeight: r.height,
            pointerEvents: cs('.janitor').pointerEvents,
            janOpacity: cs('.janitor').opacity,
            walkOpacity: cs('.sprite-walk').opacity,
            sweepOpacity: cs('.sprite-sweep').opacity,
            idleOpacity: cs('.sprite-idle').opacity,
            flip: cs('.janitor-flip').transform,
            pausedClass: document.documentElement.classList.contains('is-paused'),
            walkPlayState: cs('.sprite-walk').animationPlayState,
            janPlayState: cs('.janitor').animationPlayState,
          };
        })()
        """
    )


def main():
    with sync_playwright() as p:
        browser = p.chromium.launch(executable_path=CHROME, headless=True)
        ctx = browser.new_context(viewport={"width": 900, "height": 600}, device_scale_factor=1)
        page = ctx.new_page()
        page.goto(URL, wait_until="load")
        page.evaluate("document.fonts.ready")

        layout = page.evaluate(
            """
            (() => {
              const q = (s) => document.querySelector(s);
              const cs = (s) => getComputedStyle(q(s));
              return {
                status: q('.status').textContent.trim(),
                footer: q('.footer').textContent.replace(/\\s+/g, ' ').trim(),
                versionMatches: (document.body.innerText.match(/v0\\.1\\.0/g) || []).length,
                wordmark: cs('.wordmark').fontSize,
                dimO: cs('.wordmark-dim').color,
                barW: cs('.bar').width,
                barH: cs('.bar').height,
                barBg: cs('.bar').backgroundColor,
                panelW: cs('.scan').width,
                panelH: cs('.scan').height,
                panelBorder: cs('.scan').borderLeftWidth + ' ' + cs('.scan').borderLeftColor,
                footerLeft: cs('.footer').left,
                footerBottom: cs('.footer').bottom,
              };
            })()
            """
        )
        print("LAYOUT", layout)

        page.screenshot(path=str(HERE / "shot-0s.png"))
        print("T0", state(page))

        wait_until(page, 1800)
        print("T1.8 (delay holds)", state(page))
        wait_until(page, 2300)
        print("T2.3 (entering)", state(page))

        for t, expected in ((3, 800), (4, 700), (8, 300), (15, 550), (19, 865)):
            wait_until(page, t * 1000)
            if t == 8:
                # The CSS animation starts a few dozen ms after page load, so at
                # page-time 8.0 the first sweep frame is not visible yet. Lock to
                # the actual sweep visibility instead of the nominal page time.
                page.wait_for_function(
                    "parseFloat(getComputedStyle(document.querySelector('.sprite-sweep')).opacity) === 1",
                    polling=10,
                )
            page.screenshot(path=str(HERE / f"shot-{t}s.png"))
            s = state(page)
            print(f"T{t} expectedLeft~{expected} actualLeft={s['janLeft']} pathTime={s['pathTime']} "
                  f"walk={s['walkOpacity']} sweep={s['sweepOpacity']} flip={s['flip']}")
            if t == 8:
                hit = page.evaluate(
                    """
                    (() => {
                      const el = document.elementFromPoint(350, 540);
                      return { tag: el.tagName, cls: el.className, isJanitor: !!el.closest('.janitor') };
                    })()
                    """
                )
                print("HIT at x=300", hit)
                for sample_ms in (8250, 8700, 9300, 9650):
                    wait_until(page, sample_ms)
                    bg = page.evaluate(
                        "getComputedStyle(document.querySelector('.sprite-sweep')).backgroundPosition"
                    )
                    print(f"SWEEP SAMPLE {sample_ms} bg={bg} pathTime={state(page)['pathTime']}")
            if t == 15:
                # Sample the 0.15 s hidden gap and the first frame of the new loop.
                wait_until(page, 18550)
                print("T18.55 (hidden gap)", state(page))
                wait_until(page, 18750)
                print("T18.75 (new cycle)", state(page))

        # Synthetic visibilitychange: listener + pause rule, not a real hidden tab.
        page.evaluate(
            """
            Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
            document.dispatchEvent(new Event('visibilitychange'));
            """
        )
        print("PAUSED", state(page))

        ctx.close()

        # Reduced motion: blank for 2s, then one static idle frame at the stop.
        ctx2 = browser.new_context(
            viewport={"width": 900, "height": 600},
            device_scale_factor=1,
            reduced_motion="reduce",
        )
        page2 = ctx2.new_page()
        page2.goto(URL, wait_until="load")
        page2.evaluate("document.fonts.ready")
        wait_until(page2, 900)
        print("REDUCED 0.9", state(page2))
        wait_until(page2, 2500)
        page2.screenshot(path=str(HERE / "shot-reduced-2_5s.png"))
        print("REDUCED 2.5", state(page2))
        print(
            "REDUCED idle bg",
            page2.evaluate("getComputedStyle(document.querySelector('.sprite-idle')).backgroundPosition"),
        )
        ctx2.close()
        browser.close()

    for name in ("shot-0s.png", "shot-3s.png", "shot-4s.png", "shot-8s.png",
                 "shot-15s.png", "shot-19s.png", "shot-reduced-2_5s.png"):
        im = Image.open(HERE / name).convert("RGB")
        print("SIZE", name, im.size)
        if name == "shot-8s.png":
            crop = im.crop((290, 480, 410, 595))
            colors = crop.getcolors(maxcolors=1000000)
            extra = [(c, rgb) for c, rgb in colors if rgb not in PALETTE]
            print("SPRITE COLORS", len(colors), "extra", extra)


if __name__ == "__main__":
    main()
