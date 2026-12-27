// YouTube sends computers back to the full site, so the pages of the mobile
// one are asked for as a phone would.
const AGENT = "Mozilla/5.0 (Android 16; Mobile; rv:140.0) Gecko/140.0 Firefox/140.0";
const api = browser.webRequest;

api.onBeforeRequest.addListener(({ url }) => {
  const to = new URL(url);
  to.hostname = "m.youtube.com";
  to.searchParams.delete("app");
  return { redirectUrl: to.href };
}, { urls: ["*://www.youtube.com/*", "*://youtube.com/*"], types: ["main_frame"] }, ["blocking"]);

api.onBeforeSendHeaders.addListener(({ requestHeaders }) => {
  for (const h of requestHeaders) if (h.name.toLowerCase() === "user-agent") h.value = AGENT;
  return { requestHeaders };
}, { urls: ["*://m.youtube.com/*"] }, ["blocking", "requestHeaders"]);
