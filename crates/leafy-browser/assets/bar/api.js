/* global ExtensionAPI, Services, Cc, Ci */
// The address bar has no doors for ordinary add-ons, so this one works on the
// window itself: a label over the field, and one more button in it.
const SHEET = "data:text/css," + encodeURIComponent(`
  #leafy-host { display: none; position: absolute; inset: 0; align-items: center; pointer-events: none; font: inherit; color: inherit; white-space: nowrap; overflow: hidden; }
  #urlbar[leafy-short]:not([focused], [open]) #leafy-host { display: flex; }
  #urlbar[leafy-short]:not([focused], [open]) #urlbar-input { opacity: 0 !important; }
  #leafy-copy { margin-inline-end: 6px; list-style-image: url("chrome://global/skin/icons/edit-copy.svg"); -moz-context-properties: fill, fill-opacity; fill: currentColor; }
  #leafy-copy[done] { list-style-image: url("chrome://global/skin/icons/check.svg"); }
  #urlbar:not([leafy-web]) #leafy-copy { display: none; }
`);

this.leafyBar = class extends ExtensionAPI {
  windows = new Map();

  dress(win, short, copy) {
    const { document: doc, gBrowser } = win;
    const bar = doc.getElementById("urlbar");
    const input = bar?.querySelector("#urlbar-input, .urlbar-input");
    if (!gBrowser || !input || this.windows.has(win)) return;
    win.windowUtils.loadSheetUsingURIString(SHEET, win.windowUtils.AUTHOR_SHEET);
    const host = doc.createElement("span");
    host.id = "leafy-host";
    input.parentNode.append(host);
    const button = doc.createXULElement("image");
    button.id = "leafy-copy";
    button.className = "urlbar-icon urlbar-page-action";
    const address = () => gBrowser.currentURI;
    const update = () => {
      const uri = address();
      const web = uri.schemeIs("http") || uri.schemeIs("https");
      const mine = bar.getAttribute("pageproxystate") !== "invalid" || input.value === "";
      if (web) host.textContent = uri.displayHostPort.replace(/^www\./, "");
      bar.toggleAttribute("leafy-web", web && copy);
      bar.toggleAttribute("leafy-short", web && short && mine);
    };
    button.addEventListener("click", event => {
      event.stopPropagation();
      if (event.button) return;
      Cc["@mozilla.org/widget/clipboardhelper;1"].getService(Ci.nsIClipboardHelper).copyString(address().displaySpec);
      button.setAttribute("done", "true");
      win.setTimeout(() => button.removeAttribute("done"), 1200);
    });
    if (copy) (doc.getElementById("page-action-buttons") ?? input.parentNode.parentNode).prepend(button);
    const watch = { onLocationChange: update };
    gBrowser.addProgressListener(watch);
    const seen = new win.MutationObserver(update);
    seen.observe(bar, { attributes: true, attributeFilter: ["pageproxystate"] });
    update();
    this.windows.set(win, () => {
      seen.disconnect();
      gBrowser.removeProgressListener(watch);
      host.remove();
      button.remove();
      bar.removeAttribute("leafy-short");
      win.windowUtils.removeSheetUsingURIString(SHEET, win.windowUtils.AUTHOR_SHEET);
    });
  }

  getAPI() {
    return {
      leafyBar: {
        start: async (short, copy) => {
          const each = win => {
            const go = () => win.document.documentElement.getAttribute("windowtype") === "navigator:browser" && win.gBrowserInit?.delayedStartupFinished && this.dress(win, short, copy);
            if (!go()) Services.obs.addObserver(function late(w) {
              if (w !== win) return;
              Services.obs.removeObserver(late, "browser-delayed-startup-finished");
              go();
            }, "browser-delayed-startup-finished");
          };
          this.opened = (win, topic) => {
            if (topic === "domwindowopened") win.addEventListener("load", () => each(win), { once: true });
            else this.windows.delete(win);
          };
          Services.ww.registerNotification(this.opened);
          for (const win of Services.wm.getEnumerator("navigator:browser")) each(win);
        },
      },
    };
  }

  onShutdown(isAppShutdown) {
    if (this.opened) Services.ww.unregisterNotification(this.opened);
    if (!isAppShutdown) for (const undo of this.windows.values()) undo();
  }
};
