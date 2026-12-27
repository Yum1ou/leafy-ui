// Runs inside YouTube's own page, before its scripts. The two switches are
// filled in by LeafyUI.
(() => {
  const h264 = @h264@, play = @ytplay@;
  if (h264) {
    // Only H.264 is said to be playable: every graphics chip decodes it.
    const heavy = (type) => /vp0?[89]|av0?1/i.test(type || "");
    for (const media of [window.MediaSource, window.ManagedMediaSource]) {
      if (!media) continue;
      const can = media.isTypeSupported.bind(media);
      media.isTypeSupported = (type) => !heavy(type) && can(type);
    }
    const proto = HTMLMediaElement.prototype, can = proto.canPlayType;
    proto.canPlayType = function (type) { return heavy(type) ? "" : can.call(this, type); };
    const caps = navigator.mediaCapabilities;
    if (caps) {
      const ask = caps.decodingInfo.bind(caps);
      caps.decodingInfo = (what) => heavy(what?.video?.contentType)
        ? Promise.resolve({ supported: false, smooth: false, powerEfficient: false, configuration: what }) : ask(what);
    }
  }
  if (play) {
    // The page never learns that it is out of sight...
    for (const name of ["hidden", "webkitHidden", "mozHidden"]) Object.defineProperty(Document.prototype, name, { get: () => false, configurable: true });
    for (const name of ["visibilityState", "webkitVisibilityState"]) Object.defineProperty(Document.prototype, name, { get: () => "visible", configurable: true });
    for (const name of ["visibilitychange", "webkitvisibilitychange", "mozvisibilitychange"]) window.addEventListener(name, (e) => e.stopImmediatePropagation(), true);
    // ...nor that nobody has moved the mouse for hours ("Still watching?").
    setInterval(() => { window._lact = Date.now(); }, 30000);
    document.addEventListener("yt-popup-opened", (e) => {
      if (e.detail?.nodeName !== "YT-CONFIRM-DIALOG-RENDERER") return;
      const film = document.querySelector("#movie_player video, video");
      if (!film?.paused) return;
      e.detail.querySelector("#confirm-button button, #confirm-button")?.click();
      film.play();
    });
  }
})();
