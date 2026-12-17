// Point the download buttons at the newest Lowdy for Roblox installer.
// Without JavaScript, or if GitHub doesn't answer, they open the releases page.
fetch('https://api.github.com/repos/IAmDrCat/Lowdy-Account-Manager-Roblox-/releases/latest')
  .then((r) => (r.ok ? r.json() : Promise.reject()))
  .then((rel) => {
    const exe = rel.assets.find((a) => /-setup\.exe$/i.test(a.name)) || rel.assets.find((a) => /\.msi$/i.test(a.name));
    if (!exe) return;
    const mb = Math.max(1, Math.round(exe.size / 1e6));
    document.querySelectorAll('[data-latest]').forEach((a) => (a.href = exe.browser_download_url));
    document.querySelectorAll('[data-version]').forEach((s) => (s.textContent = `Version ${rel.tag_name.replace(/^v/, '')}, about ${mb} MB. `));
  })
  .catch(() => {});
