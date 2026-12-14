(() => {
  const STORAGE_KEY = "recall-overview-lang";
  const zhLocale = window.__RECALL_ZH_LOCALE__ || null;

  const enCopy = {};
  document.querySelectorAll("[data-copy]").forEach((el) => {
    const key = el.dataset.copy;
    if (key && !(key in enCopy)) enCopy[key] = el.textContent;
  });

  const enRailTitles = {};
  document.querySelectorAll("[data-rail-key]").forEach((el) => {
    const key = el.dataset.railKey;
    if (key) enRailTitles[key] = el.getAttribute("data-rail-title") || "";
  });

  const enLabels = {};
  document.querySelectorAll("[data-label]").forEach((el) => {
    const key = el.dataset.label;
    if (key && !(key in enLabels)) enLabels[key] = el.getAttribute("aria-label") || "";
  });

  const descMeta = document.querySelector('meta[name="description"]');
  const diagramPairs = [
    { key: "arch", img: document.getElementById("arch-diagram-img"), link: document.getElementById("arch-diagram-link") },
    { key: "usage", img: document.getElementById("usage-diagram-img"), link: document.getElementById("usage-diagram-link") },
    { key: "tui", img: document.getElementById("tui-diagram-img"), link: document.getElementById("tui-diagram-link") },
    { key: "fh", img: document.getElementById("fh-diagram-img"), link: document.getElementById("fh-diagram-link") },
    { key: "ext", img: document.getElementById("ext-diagram-img"), link: document.getElementById("ext-diagram-link") }
  ];

  const enDiagrams = {};
  for (const pair of diagramPairs) {
    enDiagrams[pair.key] = {
      src: pair.img ? pair.img.getAttribute("src") || "" : "",
      alt: pair.img ? pair.img.getAttribute("alt") || "" : "",
      href: pair.link ? pair.link.getAttribute("href") || "" : ""
    };
  }

  const enMeta = {
    title: document.title,
    description: descMeta ? descMeta.getAttribute("content") || "" : ""
  };

  const sections = [...document.querySelectorAll("main > .chapter[id]")];

  const normalizeLang = (raw) => {
    if (!raw) return null;
    const value = String(raw).trim().toLowerCase();
    if (value.startsWith("zh")) return "zh-CN";
    if (value.startsWith("en")) return "en";
    return null;
  };

  const detectInitialLang = () => {
    if (!zhLocale) return "en";
    const params = new URLSearchParams(window.location.search);
    const fromQuery = normalizeLang(params.get("lang"));
    if (fromQuery) return fromQuery;

    try {
      const fromStorage = normalizeLang(window.localStorage.getItem(STORAGE_KEY));
      if (fromStorage) return fromStorage;
    } catch {}

    const browserLangs = Array.isArray(navigator.languages) && navigator.languages.length
      ? navigator.languages
      : [navigator.language || ""];
    for (const candidate of browserLangs) {
      const matched = normalizeLang(candidate);
      if (matched) return matched;
    }
    return "en";
  };

  let currentLang = "en";

  const applyLocale = (lang, persistChoice) => {
    const isZh = lang === "zh-CN" && Boolean(zhLocale);
    currentLang = isZh ? "zh-CN" : "en";
    const root = document.documentElement;

    document.title = isZh ? zhLocale.meta.title : enMeta.title;
    if (descMeta) {
      descMeta.setAttribute("content", isZh ? zhLocale.meta.description : enMeta.description);
    }

    const copyMap = isZh ? zhLocale.copy : enCopy;
    document.querySelectorAll("[data-copy]").forEach((el) => {
      const val = copyMap[el.dataset.copy];
      if (typeof val === "string") el.textContent = val;
    });

    const labelMap = isZh ? zhLocale.labels : enLabels;
    document.querySelectorAll("[data-label]").forEach((el) => {
      const val = labelMap[el.dataset.label];
      if (typeof val === "string") el.setAttribute("aria-label", val);
    });

    const railMap = isZh ? zhLocale.railTitles : enRailTitles;
    sections.forEach((sec) => {
      const key = sec.dataset.railKey;
      if (key && railMap[key]) sec.setAttribute("data-rail-title", railMap[key]);
    });

    for (const pair of diagramPairs) {
      const target = isZh && zhLocale.diagrams && zhLocale.diagrams[pair.key]
        ? zhLocale.diagrams[pair.key]
        : enDiagrams[pair.key];
      if (pair.img && target) {
        pair.img.setAttribute("src", target.src);
        pair.img.setAttribute("alt", target.alt);
      }
      if (pair.link && target) {
        pair.link.setAttribute("href", target.href);
      }
    }

    root.lang = currentLang;
    root.dataset.deckPdf = isZh ? "./recall-overview-zh.pdf" : "./recall-overview.pdf";
    root.dataset.deckPdfLabel = isZh ? "\u4e0b\u8f7d\u4e2d\u6587 PDF" : "Download English PDF";
    if (zhLocale) {
      root.dataset.deckLangCode = isZh ? "EN" : "ZH";
      root.dataset.deckLangLabel = isZh
        ? "Switch to English"
        : (zhLocale.ui && zhLocale.ui.switchToZh) || "\u5207\u6362\u4e3a\u4e2d\u6587";
    } else {
      delete root.dataset.deckLangCode;
      delete root.dataset.deckLangLabel;
    }

    document.dispatchEvent(new CustomEvent("blueprint:deck-refresh", { bubbles: true }));

    if (persistChoice) {
      try {
        window.localStorage.setItem(STORAGE_KEY, currentLang);
      } catch {}
      try {
        const url = new URL(window.location.href);
        url.searchParams.set("lang", currentLang);
        history.replaceState(null, "", url.toString());
      } catch {}
    }
  };

  const toggleLocale = () => {
    if (!zhLocale) return;
    applyLocale(currentLang === "zh-CN" ? "en" : "zh-CN", true);
  };

  document.addEventListener("blueprint:lang-toggle", toggleLocale);

  currentLang = detectInitialLang();
  applyLocale(currentLang, false);
})();
