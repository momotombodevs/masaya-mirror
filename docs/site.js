// Masaya landing: ES/EN toggle and the phone menu.
// The page is complete without it: Spanish is the HTML, every link and <details> works natively.
(function () {
  var root = document.documentElement;
  root.classList.remove('no-js');
  root.classList.add('js');

  // ---------- strings ----------
  // Spanish comes from the HTML itself.
  var ES = {};
  var EN = {
    'meta.title': 'Masaya: mirror and control your Android from your Mac',
    'meta.desc':
      'Free, native macOS app to mirror and control your Android with mouse and keyboard, over USB or Wi-Fi via QR. Screenshots, recording, audio and clipboard. MIT.',
    'meta.ogTitle': 'Masaya: your Android, on the big screen',
    'meta.ogAlt': 'The Masaya logo and the headline “Your Android, on the big screen.”',
    'nav.skip': 'Skip to content',
    'nav.label': 'Main',
    'nav.lang': 'Language',
    'nav.menu': 'Menu',
    'nav.menuLabel': 'Main menu',
    'nav.features': 'Features',
    'nav.keys': 'Shortcuts',
    'nav.help': 'Help',
    'nav.download': 'Download',

    'hero.title': 'Your Android, on the big screen.',
    'hero.lead':
      'Mirror and control your Android from your Mac with mouse and keyboard. A native, lightweight app, free and open source.',
    'dl.mac': 'Download for macOS',
    'hero.downloads': 'See downloads',
    'hero.code': 'Code on GitHub',
    'hero.note':
      'For macOS 14 or later on Apple Silicon. Needs <a href="#empezar">adb (Android platform-tools)</a>.',
    'hero.winLabel': 'Masaya window showing the screen of an Android phone',
    'call.quality': 'Quality',
    'call.qualityV': '1920 px at 16 Mbps',
    'call.codec': 'Codec',
    'call.codecV': 'H.264 or H.265',
    'call.conn': 'Connection',
    'call.connV': 'USB, or Wi-Fi with a QR code',
    'call.shot': 'Screenshot',
    'call.rec': 'Record or stop',
    'call.back': '“Back” on the phone',
    'call.backV': 'right-click',
    'call.apk': 'Install an APK',
    'call.apkV': 'drop the .apk in',
    'chip.shot': '⇧⌘S screenshot',
    'chip.rec': '⇧⌘R record',

    'perk.accounts': 'No accounts',
    'perk.accountsV': 'No sign-up, no email',
    'perk.ads': 'No ads',
    'perk.adsV': 'No paid plans',
    'perk.local': 'No telemetry',
    'perk.localV': 'No cloud, no analytics',
    'perk.open': 'Open source',
    'perk.openV': 'MIT license, built in Rust',

    'feat.title': 'Test apps on a real phone',
    'feat.sub':
      'See the screen, control it and keep a record of what happens, with no app to install on the phone.',
    'feat.windows': 'One window per device',
    'feat.windowsV':
      'Open several phones at once, each with its own toolbar and navigation. If one disconnects, it reconnects on its own.',
    'feat.windowsAlt': 'The Masaya device list',
    'feat.qr': 'Wi-Fi with a QR code',
    'feat.qrV': 'No cable, no IP addresses: scan the code from Wireless debugging.',
    'feat.qrAlt': 'The QR code that pairs the phone over Wi-Fi',
    'feat.toolbarAlt': 'The toolbar of the phone window',
    'ui.shot': 'screenshot',
    'ui.rec': 'record',
    'feat.capture': 'Screenshots and recording',
    'feat.captureV':
      'From the toolbar or with shortcuts. Record an MP4 or a GIF, and choose whether each screenshot is previewed, copied or saved.',
    'spec.control': 'Full control',
    'spec.controlV':
      'Taps, dragging, scroll wheel, trackpad and a keyboard that types accents. Right-click is “Back” and middle-click is “Home”.',
    'spec.audio': 'Audio and clipboard',
    'spec.audioV': 'Hear the phone on your Mac and share the text you copy: ⌘V pastes it on the phone.',
    'spec.apk': 'Install APKs',
    'spec.apkV': 'Drag the file onto the window, or pick it from the toolbar.',
    'spec.quality': 'Adjustable quality',
    'spec.qualityV':
      'Presets from 1280 to 2560 px, resolution up to 3840 px, bit rate and H.264 or H.265 codec.',
    'spec.settings': 'Settings and diagnostics',
    'spec.settingsV':
      '<kbd>⌘,</kbd> opens quality, language, audio, clipboard and phone options, plus “Copy diagnostics” to report a problem.',
    'spec.theme': 'Light and dark',
    'spec.themeV': 'Follows your system theme. In Spanish and English, switchable live.',

    'start.title': 'Up and running in three steps',
    'start.s1': 'Install Masaya',
    'start.s1V':
      'Download the DMG of the <a href="https://github.com/momotombodevs/masaya-mirror/releases/latest">latest release</a>, open it and drag Masaya to Applications.',
    'start.s2': 'Install adb',
    'start.s2V':
      'With Homebrew: <code>brew install android-platform-tools</code>. If the app can’t find it, it takes you to the official download or lets you pick your own.',
    'start.s3': 'Connect the phone',
    'start.s3V':
      'Turn on Developer options → USB debugging. Connect it with a cable or over Wi-Fi with a QR code, and click it to open its window.',
    'term.title': 'Terminal',
    'term.c1': '# device: ready to open in Masaya',
    'term.c2': '# unauthorized: accept the prompt on the phone',
    'req.title': 'Requirements',
    'req.os': 'A Mac with Apple Silicon',
    'req.osV':
      'M1 or later, with macOS 14 or later. On Windows, Linux or an Intel Mac? Their last version is <a href="https://github.com/momotombodevs/masaya-mirror/releases/tag/v0.3.3">v0.3.3</a>, which no longer gets fixes.',
    'req.adbV':
      '<code>brew install android-platform-tools</code>, or Android’s official download. The app doesn’t bundle it.',
    'req.phone': 'An Android phone',
    'req.phoneV': 'With Developer options and USB debugging turned on.',

    'inst.title': 'The first time you open it',
    'inst.sub': 'If macOS says it can’t verify the developer, allow it once.',
    'inst.blocked': 'If macOS blocks it',
    'inst.mac1': 'Move Masaya to <b>Applications</b> and open it.',
    'inst.mac2': 'Go to <b>System Settings → Privacy &amp; Security</b>.',
    'inst.mac3': 'Click <b>Open Anyway</b> and confirm. After that it opens without asking.',
    'inst.macDlg': 'Open “Masaya”?',
    'inst.macDlgV': 'macOS cannot verify the developer.',
    'inst.cancel': 'Cancel',
    'inst.open': 'Open Anyway',
    'inst.update': 'Updating',
    'inst.updateV':
      'The app doesn’t check for updates on its own. Download the new DMG from <a href="https://github.com/momotombodevs/masaya-mirror/releases">GitHub Releases</a> and replace Masaya in Applications: your settings are kept.',

    'keys.title': 'Keep your hands on the keyboard',
    'keys.sub': 'Menu shortcuts work even while the video has the focus. Every other key goes to the phone.',
    'keys.menu': 'Menu shortcuts',
    'keys.shot': 'Take screenshot',
    'keys.rec': 'Record or stop',
    'keys.refresh': 'Refresh the list',
    'keys.wifi': 'Connect over Wi-Fi',
    'keys.settings': 'Settings',
    'keys.rotate': 'Rotate the screen',
    'keys.volUp': 'Volume up',
    'keys.volDown': 'Volume down',
    'keys.power': 'Power button',
    'keys.onTop': 'Always on top',
    'keys.full': 'Full screen',
    'keys.devices': 'Devices window',
    'keys.close': 'Close the window',
    'keys.min': 'Minimize',
    'keys.mirror': 'In the phone window',
    'keys.tap': 'Tap',
    'keys.click': 'Click',
    'keys.swipe': 'Swipe',
    'keys.drag': 'Drag',
    'keys.scroll': 'Scroll',
    'keys.wheel': 'Wheel or trackpad',
    'keys.back': '“Back”',
    'keys.rightClick': 'Right-click',
    'keys.home': '“Home”',
    'keys.middleClick': 'Middle-click',
    'keys.paste': 'Paste what you copied on the Mac',
    'keys.note':
      'Typed text reaches the phone with accents and symbols. Arrows, Return, Delete and Tab go as keys. ⌘← also rotates the screen, and “Home” and “Recents” are on the navigation bar. ⌘V and ⌃V paste through the shared clipboard, which is on by default.',

    'vs.title': 'What Vysor charges for is included here',
    'vs.label': 'Comparison table with Vysor',
    'vs.feature': 'Feature',
    'vs.free': 'Vysor free',
    'vs.wifiUs': 'Included',
    'vs.wifiThem': 'Pro only',
    'vs.quality': 'Quality',
    'vs.qualityUs': 'Adjustable, up to 3840 px',
    'vs.qualityThem': 'Limited; HD in Pro',
    'vs.ads': 'Ads',
    'vs.adsUs': 'None',
    'vs.adsThem': 'Yes; Pro removes them',
    'vs.plans': 'Plans',
    'vs.plansUs': 'No locked features',
    'vs.plansThem': 'Paid Pro plan',
    'vs.note': 'Based on Vysor’s public plans, which change over time: check their site.',

    'faq.title': 'Frequently asked questions',
    'faq.q1': 'Is it free?',
    'faq.a1':
      'Yes. Masaya is free and open source under the MIT license: no ads, no paid plans and no locked features.',
    'faq.q2': 'Which Mac do I need?',
    'faq.a2':
      'A Mac with Apple Silicon (M1 or later) and macOS 14 or later. On Windows, Linux or an Intel Mac, the last version is v0.3.3, which no longer gets fixes.',
    'faq.q3': 'The app says “adb not found”',
    'faq.a3':
      'Install it with brew install android-platform-tools, click “Download platform-tools” to open Android’s official page, or pick the adb you already have with “Choose adb…”. Then click “Try again”.',
    'faq.q4': 'My phone shows up as “Unauthorized”',
    'faq.a4':
      'Unlock the phone and accept the “Allow USB debugging?” prompt. Tick “Always allow from this computer” so it doesn’t ask again.',
    'faq.q5': 'Do I need a cable?',
    'faq.a5':
      'No. You can pair over Wi-Fi by scanning a QR code from Wireless debugging. The phone and the Mac must be on the same network.',
    'faq.q6': 'Does it work with iPhone?',
    'faq.a6': 'No. Masaya works with Android phones and tablets.',
    'faq.q7': 'Does it send my data to the internet?',
    'faq.a7':
      'No. There are no accounts, analytics or telemetry. Your screen, your screenshots and what you type stay between your Mac and your phone, and the app doesn’t go online on its own: you download updates yourself from GitHub Releases.',

    'foot.label': 'Footer',
    'foot.guide': 'Guide',
    'foot.privacy': 'Privacy',
    'foot.license': 'MIT License',

    'pv.metaTitle': 'Privacy policy — Masaya',
    'pv.metaDesc': 'Masaya collects and sends no personal data. Everything is processed on your Mac.',
    'pv.title': 'Privacy policy',
    'pv.stamp': 'Last updated: November 30, 2026.',
    'pv.summary': 'Summary',
    'pv.summaryV':
      'Masaya is a native macOS app that runs on your Mac. It doesn’t collect personal data, store it on servers or share it, and it includes no analytics or telemetry.',
    'pv.what': 'What is processed, and where',
    'pv.screen':
      '<strong>The device’s screen and audio:</strong> the video and, if you turn it on, the audio travel from the phone to your Mac over USB or your local network, and are shown and played in Masaya. They don’t leave your network.',
    'pv.captures':
      '<strong>Screenshots and recordings:</strong> saved only to the folder you choose. The app doesn’t upload them anywhere.',
    'pv.input':
      '<strong>Mouse and keyboard input:</strong> sent to the connected device to control it, and not logged.',
    'pv.clipboard':
      '<strong>Clipboard:</strong> with the shared clipboard on, the text you copy passes between your Mac and the connected phone. The app doesn’t log it.',
    'pv.settings':
      '<strong>Settings and logs:</strong> language, quality, save folder and the like are stored locally on your Mac. The app log (<code>~/Library/Logs/Masaya</code>) stays on your Mac too; the diagnostics report is only copied when you ask for it, and you decide whether to share it.',
    'pv.apk': '<strong>APKs:</strong> the files you install are sent straight to the device.',
    'pv.network': 'Network connections',
    'pv.networkV':
      'The app has no servers of its own and sends your data nowhere. The Wi-Fi connection uses your local network (mDNS discovery and <code>adb</code>) between your Mac and your phone. If you need to download <code>adb</code>, the app opens Android’s official page (developer.android.com) in your browser; that download happens between you and that site.',
    'pv.updates':
      'The app doesn’t go online on its own; you download updates yourself from GitHub Releases. GitHub, like any website, may log the IP address of that download under its own policy.',
    'pv.content': 'Content on your screen',
    'pv.contentV':
      'What your phone shows may include sensitive information. Screenshots and recordings will contain it too: protect them like any other file.',
    'pv.minors': 'Minors and third parties',
    'pv.minorsV':
      'The app collects no data, so it doesn’t share any with third parties or collect any from minors.',
    'pv.changes': 'Changes',
    'pv.changesV':
      'If this policy changes, we’ll update the date above and publish the new version on this page.',
    'pv.contact': 'Contact',
    'pv.contactV':
      'Write to us by opening an issue on <a href="https://github.com/momotombodevs/masaya-mirror/issues">GitHub</a>.',
  };

  var TRANSLATED_ATTRIBUTE_BY_SUFFIX = { label: 'aria-label', alt: 'alt', content: 'content' };

  var textNodes = document.querySelectorAll('[data-i18n]');
  var attrNodes = [];
  Object.keys(TRANSLATED_ATTRIBUTE_BY_SUFFIX).forEach(function (name) {
    document.querySelectorAll('[data-i18n-' + name + ']').forEach(function (el) {
      attrNodes.push({ el: el, attr: TRANSLATED_ATTRIBUTE_BY_SUFFIX[name], key: el.getAttribute('data-i18n-' + name) });
    });
  });
  // Snapshot the Spanish HTML once, so switching back needs no reload.
  textNodes.forEach(function (el) {
    var key = el.getAttribute('data-i18n');
    if (!(key in ES)) ES[key] = el.innerHTML;
  });
  attrNodes.forEach(function (n) {
    if (!(n.key in ES)) ES[n.key] = n.el.getAttribute(n.attr);
  });

  function alternate(lang) {
    var link = document.querySelector('link[rel="alternate"][hreflang="' + lang + '"]');
    return link && link.href;
  }

  function faqStructuredDataFromVisibleFaq(lang) {
    var ld = document.getElementById('faq-ld');
    if (!ld) return;
    var clean = function (el) {
      return el.textContent.replace(/\s+/g, ' ').trim();
    };
    ld.textContent = JSON.stringify({
      '@context': 'https://schema.org',
      '@type': 'FAQPage',
      inLanguage: lang,
      mainEntity: Array.prototype.map.call(document.querySelectorAll('.d-faq details'), function (d) {
        return {
          '@type': 'Question',
          name: clean(d.querySelector('summary')),
          acceptedAnswer: { '@type': 'Answer', text: clean(d.querySelector('p')) },
        };
      }),
    });
  }

  var current = 'es';
  function apply(lang) {
    current = lang === 'en' ? 'en' : 'es';
    var dict = current === 'en' ? EN : ES;
    var pick = function (key) {
      return key in dict ? dict[key] : ES[key];
    };
    textNodes.forEach(function (el) {
      var html = pick(el.getAttribute('data-i18n'));
      if (el.innerHTML !== html) el.innerHTML = html;
    });
    attrNodes.forEach(function (n) {
      n.el.setAttribute(n.attr, pick(n.key));
    });
    root.lang = current;

    var url = alternate(current);
    if (url) {
      var canonical = document.querySelector('link[rel="canonical"]');
      var ogUrl = document.querySelector('meta[property="og:url"]');
      if (canonical) canonical.href = url;
      if (ogUrl) ogUrl.content = url;
    }
    var locale = document.querySelector('meta[property="og:locale"]');
    var other = document.querySelector('meta[property="og:locale:alternate"]');
    if (locale) locale.content = current === 'en' ? 'en_US' : 'es_ES';
    if (other) other.content = current === 'en' ? 'es_ES' : 'en_US';

    document.querySelectorAll('.d-lang a').forEach(function (a) {
      if (a.getAttribute('data-lang') === current) a.setAttribute('aria-current', 'true');
      else a.removeAttribute('aria-current');
    });
    faqStructuredDataFromVisibleFaq(current);

    var here = new URL(location.href);
    if (current === 'en') here.searchParams.set('lang', 'en');
    else here.searchParams.delete('lang');
    if (here.href !== location.href) history.replaceState(history.state, '', here.href);
  }

  function stored() {
    try {
      return localStorage.getItem('masaya-lang');
    } catch (e) {
      return null;
    }
  }
  function store(lang) {
    try {
      localStorage.setItem('masaya-lang', lang);
    } catch (e) {
      /* private mode or blocked storage: the choice just won't persist */
    }
  }

  var param = /[?&]lang=(en|es)\b/.exec(location.search);
  if (param) store(param[1]);
  apply(param ? param[1] : stored() || 'es');

  document.querySelectorAll('.d-lang a').forEach(function (a) {
    a.addEventListener('click', function (e) {
      if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) return;
      e.preventDefault();
      var lang = a.getAttribute('data-lang');
      apply(lang);
      store(lang);
    });
  });

  // ---------- phone menu (<details>): close it after picking a link, on Escape or outside ----------
  var menu = document.querySelector('.d-menu');
  if (menu) {
    var close = function () {
      menu.open = false;
    };
    menu.querySelectorAll('a').forEach(function (a) {
      a.addEventListener('click', close);
    });
    document.addEventListener('keydown', function (e) {
      if (e.key === 'Escape' && menu.open) {
        close();
        menu.querySelector('summary').focus();
      }
    });
    document.addEventListener('click', function (e) {
      if (menu.open && !menu.contains(e.target)) close();
    });
  }
})();
