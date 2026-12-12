export const createDeckControls = (root) => {
  const isZh = () => (root.lang || "").toLowerCase().startsWith("zh");
  const zhDefaults = {
    backToTop: "\u56de\u5230\u9876\u90e8",
    downloadPdf: "\u4e0b\u8f7d PDF",
    exitFullscreen: "\u9000\u51fa\u5168\u5c4f",
    fullscreen: "\u5168\u5c4f",
    mobileSectionNavigation: "\u79fb\u52a8\u7aef\u7ae0\u8282\u5bfc\u822a",
    next: "\u4e0b\u4e00\u7ae0",
    printPdf: "\u5bfc\u51fa PDF",
    sectionNavigation: "\u7ae0\u8282\u5bfc\u822a",
    separator: "\uff1a",
    switchLang: "Switch to English",
  };
  const enDefaults = {
    backToTop: "Back to top",
    downloadPdf: "Download PDF",
    exitFullscreen: "Exit fullscreen",
    fullscreen: "Fullscreen",
    mobileSectionNavigation: "Mobile chapter navigation",
    next: "Next",
    printPdf: "Save as PDF",
    sectionNavigation: "Chapter navigation",
    separator: ": ",
    switchLang: "\u5207\u6362\u4e3a\u4e2d\u6587",
  };

  const label = (key) => {
    let customLabels = {};
    try {
      customLabels = JSON.parse(root.dataset.deckLabels || "{}");
    } catch {}
    const defaults = isZh() ? zhDefaults : enDefaults;
    return customLabels[key] || defaults[key] || key;
  };

  const resolveSafePdfHref = (raw) => {
    const trimmed = (raw || "").trim();
    if (!trimmed || trimmed.toLowerCase() === "off") return "";
    try {
      const parsed = new URL(trimmed, window.location.href);
      if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return "";
      return parsed.href;
    } catch {
      return "";
    }
  };

  const triggerPdf = () => {
    if ((root.dataset.deckPdf || "").trim().toLowerCase() === "off") return;
    const href = resolveSafePdfHref(root.dataset.deckPdf || "");
    if (href) {
      const link = document.createElement("a");
      link.href = href;
      let filename = "deck.pdf";
      try {
        const seg = new URL(href).pathname.split("/").pop();
        if (seg) filename = decodeURIComponent(seg);
      } catch {}
      link.download = filename;
      link.rel = "noopener noreferrer";
      document.body.appendChild(link);
      link.click();
      link.remove();
      return;
    }
    window.print();
  };

  const makePdfIcon = () => {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "1.6");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
    svg.setAttribute("aria-hidden", "true");
    svg.innerHTML = '<path d="M8 2.5v7.5M5 7.5 8 10.5l3-3M3 13h10"/>';
    return svg;
  };

  let railLangButton = null;
  let mobileLangButton = null;
  let railPdfButton = null;
  let mobilePdfButton = null;

  const dispatchLangToggle = () => {
    document.dispatchEvent(new CustomEvent("blueprint:lang-toggle", { bubbles: true }));
  };

  const syncSlots = ({ rail, railFsButton, mobileNav, mobileNext }) => {
    const code = (root.dataset.deckLangCode || "").trim();
    const langTip = (root.dataset.deckLangLabel || "").trim() || label("switchLang");
    if (!code) {
      if (railLangButton) {
        railLangButton.remove();
        railLangButton = null;
      }
      if (mobileLangButton) {
        mobileLangButton.remove();
        mobileLangButton = null;
        if (mobileNav && !mobileNav.querySelector(".mobile-deck-lang")) {
          mobileNav.classList.remove("has-lang");
        }
      }
    } else {
      if (rail && !railLangButton && !rail.querySelector(".deck-rail-lang")) {
        railLangButton = document.createElement("button");
        railLangButton.type = "button";
        railLangButton.className = "deck-rail-lang";
        railLangButton.dataset.deckAction = "lang";
        const tip = document.createElement("span");
        tip.className = "deck-rail-tip";
        const codeEl = document.createElement("span");
        codeEl.className = "deck-rail-lang-code";
        railLangButton.append(tip, codeEl);
        railLangButton.addEventListener("click", dispatchLangToggle);
        rail.insertBefore(railLangButton, railFsButton?.parentNode === rail ? railFsButton : rail.firstChild);
      }
      if (railLangButton) {
        railLangButton.setAttribute("aria-label", langTip);
        const tip = railLangButton.querySelector(".deck-rail-tip");
        const codeEl = railLangButton.querySelector(".deck-rail-lang-code");
        if (tip) tip.textContent = langTip;
        if (codeEl) codeEl.textContent = code;
      }
      if (mobileNav && !mobileLangButton && !mobileNav.querySelector(".mobile-deck-lang")) {
        mobileLangButton = document.createElement("button");
        mobileLangButton.type = "button";
        mobileLangButton.className = "mobile-deck-lang";
        mobileLangButton.dataset.deckAction = "lang";
        mobileLangButton.addEventListener("click", dispatchLangToggle);
        mobileNav.insertBefore(mobileLangButton, mobileNext?.parentNode === mobileNav ? mobileNext : null);
        mobileNav.classList.add("has-lang");
      }
      if (mobileLangButton) {
        mobileLangButton.setAttribute("aria-label", langTip);
        mobileLangButton.textContent = code;
      }
    }

    const pdfRaw = (root.dataset.deckPdf || "").trim();
    if (pdfRaw.toLowerCase() === "off") {
      if (railPdfButton) {
        railPdfButton.remove();
        railPdfButton = null;
      }
      if (mobilePdfButton) {
        mobilePdfButton.remove();
        mobilePdfButton = null;
      }
      if (mobileNav) mobileNav.classList.remove("has-pdf");
      return;
    }

    const hasStatic = Boolean(resolveSafePdfHref(pdfRaw));
    const pdfTip = (root.dataset.deckPdfLabel || "").trim() || label(hasStatic ? "downloadPdf" : "printPdf");
    if (rail && !railPdfButton && !rail.querySelector(".deck-rail-pdf")) {
      railPdfButton = document.createElement("button");
      railPdfButton.type = "button";
      railPdfButton.className = "deck-rail-pdf";
      railPdfButton.dataset.deckAction = "pdf";
      const tip = document.createElement("span");
      tip.className = "deck-rail-tip";
      railPdfButton.append(tip, makePdfIcon());
      railPdfButton.addEventListener("click", triggerPdf);
      rail.insertBefore(railPdfButton, railFsButton?.parentNode === rail ? railFsButton : rail.firstChild);
    }
    if (railPdfButton) {
      railPdfButton.setAttribute("aria-label", pdfTip);
      const tip = railPdfButton.querySelector(".deck-rail-tip");
      if (tip) tip.textContent = pdfTip;
    }
    if (mobileNav && !mobilePdfButton && !mobileNav.querySelector(".mobile-deck-pdf")) {
      mobilePdfButton = document.createElement("button");
      mobilePdfButton.type = "button";
      mobilePdfButton.className = "mobile-deck-pdf";
      mobilePdfButton.dataset.deckAction = "pdf";
      mobilePdfButton.textContent = "PDF";
      mobilePdfButton.addEventListener("click", triggerPdf);
      mobileNav.insertBefore(mobilePdfButton, mobileNext?.parentNode === mobileNav ? mobileNext : null);
      mobileNav.classList.add("has-pdf");
    }
    if (mobilePdfButton) {
      mobilePdfButton.setAttribute("aria-label", pdfTip);
    }
  };

  return { label, syncSlots, triggerPdf };
};
