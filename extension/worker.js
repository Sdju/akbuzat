const profile = chrome.storage.local.get("profile").then(async ({profile}) => {
  if (profile) return profile
  profile = crypto.randomUUID()
  await chrome.storage.local.set({profile})
  return profile
})

let port
let sequence = 0

async function publish() {
  const current = ++sequence
  const [id, tabs] = await Promise.all([profile, chrome.tabs.query({})])
  if (current !== sequence) return
  const apps = new Set()
  for (const tab of tabs) {
    if (!tab.url) continue
    const url = new URL(tab.url)
    const match = /^([a-z0-9-]+)\.ak\.localhost$/.exec(url.hostname)
    if (match && url.protocol === "https:" && url.port === "8443") apps.add(match[1])
  }
  if (!port) {
    port = chrome.runtime.connectNative("org.akbuzat.bridge")
    port.onDisconnect.addListener(() => {
      console.warn(chrome.runtime.lastError?.message || "Bridge disconnected")
      port = null
    })
  }
  port.postMessage({profile: id, apps: [...apps]})
}

for (const event of [chrome.tabs.onCreated, chrome.tabs.onUpdated,
                     chrome.tabs.onRemoved, chrome.tabs.onReplaced, chrome.alarms.onAlarm]) {
  event.addListener(publish)
}
chrome.alarms.create("sync", {periodInMinutes: 0.5})
publish()
