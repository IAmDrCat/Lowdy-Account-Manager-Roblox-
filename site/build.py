"""Writes the pages from one shared header and footer. Run: python3 build.py"""
from pathlib import Path

REPO = "https://github.com/IAmDrCat/Lowdy-launcher"
# This file is replaced with every version, so the address never has to change.
ZIP = f"{REPO}/raw/main/lowdy-launcher-windows.zip"

# Lowdy for Roblox. The link opens the newest release; assets/latest.js swaps
# it for the installer itself, so nothing here changes for a new version.
RB_REPO = "https://github.com/IAmDrCat/Lowdy-Account-Manager-Roblox-"
RB_DL = f"{RB_REPO}/releases/latest"

MC_NOTE = "Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft. Minecraft is a trademark of Mojang Synergies AB."
RB_NOTE = "Lowdy for Roblox is not affiliated with, made by or endorsed by Roblox Corporation. Roblox is a trademark of Roblox Corporation."

def page(name, title, description, body, head="", scripts="", roblox=False):
    here = lambda n: ' aria-current="page"' if n == name else ""
    repo = RB_REPO if roblox else REPO
    get = "roblox.html#download" if roblox else "index.html#download"
    mark = "assets/raspberry.svg" if roblox else "assets/mark.svg"
    top = f'''<header class="top wrap">
  <a class="brand" href="{"roblox.html" if roblox else "index.html"}"><img src="{mark}" alt="" width="30" height="30">Lowdy</a>
  <nav aria-label="Main">
    <a href="index.html"{here("index")}>Minecraft</a>
    <a href="roblox.html"{here("roblox")}>Roblox</a>
    <a class="wide" href="help.html"{here("help")}>Help</a>
    <a class="wide" href="{repo}">GitHub</a>
    <a class="get-it" href="{get}">Download</a>
  </nav>
</header>'''
    if roblox:
        note = RB_NOTE
        links = f'<a href="index.html">Lowdy for Minecraft</a><a href="roblox.html#download">Download</a><a href="{RB_REPO}/releases">What’s new</a><a href="{RB_REPO}/issues">Report a problem</a>'
    else:
        note = MC_NOTE
        links = f'<a href="index.html">Home</a><a href="roblox.html">Lowdy for Roblox</a><a href="help.html">Help</a><a href="privacy.html">Privacy</a><a href="index.html#download">Download</a><a href="{REPO}/blob/main/CHANGELOG.md">What’s new</a><a href="{REPO}/issues">Report a problem</a>'
    path = "" if name == "index" else f"{name}.html"
    robots = '<meta name="robots" content="noindex">\n<base href="/">\n' if name == "404" else f'<link rel="canonical" href="https://lowdy.app/{path}">\n'
    html = f'''<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
{robots}<title>{title}</title>
<meta name="description" content="{description}">
<meta name="theme-color" content="{"#e5396b" if roblox else "#c6d455"}">
<meta property="og:title" content="{title}">
<meta property="og:description" content="{description}">
<meta property="og:type" content="website">
<meta property="og:url" content="https://lowdy.app/{path}">
<meta property="og:image" content="https://lowdy.app/assets/share.png">
<meta name="twitter:card" content="summary_large_image">
<link rel="icon" href="{"assets/raspberry.svg" if roblox else "assets/icon.svg"}" type="image/svg+xml">
<link rel="preload" href="assets/InterDisplay-Bold.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="assets/site.css">
{head}</head>
<body{' class="rb"' if roblox else ""}>
<a class="skip" href="#main">Skip to content</a>
{body.replace("{{top}}", top).strip()}
<footer>
  <div class="wrap">
    <p>{note}</p>
    <nav aria-label="Footer">{links}</nav>
  </div>
</footer>
{scripts}</body>
</html>
'''
    Path(f"{name}.html").write_text(html, encoding="utf-8")

page("index", "Lowdy Launcher for Minecraft: Java Edition",
  "A free Windows launcher for Minecraft: Java Edition. Keep every version, its mods and its worlds apart, bring your stuff from other launchers, and run a server for your friends.",
  f'''
<div class="hero">
{{{{top}}}}
<main id="main" class="wrap">
  <div class="pitch">
    <h1>One launcher for every Minecraft you play</h1>
    <div>
      <p class="lead">Lowdy keeps each version with its own worlds, mods and settings. It gets the right Java, finds mods that fit, and runs a server for your friends.</p>
      <a class="button" href="{ZIP}">Download for Windows</a>
      <p class="state">Free, for Windows 10 and 11. <a href="#download">How to install it</a></p>
    </div>
  </div>
</main>
<img class="window" src="assets/app-home.webp" width="1960" height="1320" alt="The Lowdy window. An instance called Survival is open, with a Play button and two worlds that can be played or backed up.">
<canvas id="cliff" aria-hidden="true"></canvas>
</div>

<section class="band" id="features">
  <div class="wrap split">
    <div>
      <h2>Nothing gets mixed up</h2>
      <p class="say">Run a modded world on an older version next to a plain one on the newest. A change in one never touches the other.</p>
      <ul class="points">
        <li><b>Pick any version</b><span>Releases, snapshots, betas and alphas, straight from Mojang’s own list.</span></li>
        <li><b>Choose a mod loader</b><span>Fabric, Quilt, NeoForge or Forge. Lowdy keeps the same version until you change it.</span></li>
        <li><b>Back up a world</b><span>Make a copy before you try something, or start the game straight into a world.</span></li>
        <li><b>Delete without panic</b><span>Deleted worlds and instances go to the recycle bin.</span></li>
      </ul>
    </div>
    <img loading="lazy" src="assets/app-new.webp" width="1166" height="1114" alt="The New instance window, with a name, a list of Minecraft versions and a choice of mod loaders.">
  </div>
</section>

<section class="band sky" id="mods">
  <div class="wrap">
    <h2>Only see mods that fit</h2>
    <p class="say">Search Modrinth and CurseForge inside Lowdy. It leaves out everything without a file for your version and mod loader.</p>
    <ul class="points across">
      <li><b>The mods your mods need</b><span>Lowdy adds them at the same time.</span></li>
      <li><b>Modpacks in one click</b><span>Pick one and it becomes its own instance, ready to play.</span></li>
      <li><b>Updates when you want them</b><span>Update mods, or turn one off without deleting it.</span></li>
      <li><b>Help after a crash</b><span>Lowdy says what probably went wrong, and gives you a link to the log for whoever is helping you.</span></li>
    </ul>
  </div>
</section>

<section class="band day" id="servers">
  <div class="wrap">
    <div class="over">
      <h2>Run a server for your friends</h2>
      <p class="say">Pick Vanilla, Paper, Fabric, Quilt, NeoForge or Forge and press Start. It runs on your computer while Lowdy is open.</p>
    </div>
    <img loading="lazy" src="assets/app-server.webp" width="1960" height="1320" alt="A running server called Friends SMP with two players, its console, and buttons for Stop, Restart and Join.">
    <ul class="points across">
      <li><b>You decide who gets in</b><span>New servers only let in players you invited.</span></li>
      <li><b>Backups while you play</b><span>Lowdy saves the world every few hours without stopping the server.</span></li>
      <li><b>Plugins, mods and packs</b><span>Add them one by one, or start from a server modpack.</span></li>
      <li><b>Back online after a crash</b><span>The server starts again on its own.</span></li>
    </ul>
  </div>
</section>

<section class="band">
  <div class="wrap split flip">
    <img loading="lazy" src="assets/app-skin.webp" width="1410" height="1090" alt="The skin window. A figure wears a green shirt and can be turned around, next to choices for skin, arms, cape and name.">
    <div>
      <h2>Try a skin on first</h2>
      <p class="say">Turn the figure around, then wear it. Lowdy keeps the skins you used before, so you can switch back.</p>
      <ul class="points">
        <li><b>Capes and names too</b><span>Choose a cape you own, or change your player name.</span></li>
        <li><b>More than one account</b><span>Add as many as you like, and give an instance its own.</span></li>
        <li><b>New account, no name yet?</b><span>Pick your player name right in Lowdy.</span></li>
      </ul>
    </div>
  </div>
</section>

<section class="band sky" id="move">
  <div class="wrap split">
    <div>
      <h2>Bring your worlds with you</h2>
      <p class="say">Lowdy finds what you have in Prism Launcher, MultiMC, ATLauncher, CurseForge and the Minecraft Launcher.</p>
      <p class="say">It makes its own copy, so the other launcher keeps working as before. You can also open a modpack file, or export an instance for a friend.</p>
    </div>
    <img loading="lazy" src="assets/app-import.webp" width="1170" height="839" alt="The Import window, listing instances found in ATLauncher, Prism Launcher and the Minecraft Launcher, each with a Copy button.">
  </div>
</section>

<section class="band">
  <div class="wrap">
    <h2>Good to know</h2>
    <dl class="facts">
      <div><dt>Do I need to own Minecraft?</dt><dd>For the full game, yes: an account with Minecraft: Java Edition. The demo works without signing in, on Minecraft 1.6 and later.</dd></div>
      <div><dt>Does Lowdy see my password?</dt><dd>No. You sign in on Microsoft’s own page, in your browser.</dd></div>
      <div><dt>Can I play offline?</dt><dd>Yes. Installed versions start in single player once you’ve signed in.</dd></div>
      <div><dt>Does it update itself?</dt><dd>Yes. It downloads the new version, and puts it in when you close Lowdy.</dd></div>
      <div><dt>Are there ads or tracking?</dt><dd>No. <a href="privacy.html">See everything Lowdy connects to</a>.</dd></div>
      <div><dt>Does it run on Mac or Linux?</dt><dd>There is no download for them, only for 64&#8209;bit Windows 10 and 11.</dd></div>
    </dl>
  </div>
</section>

<section class="band get" id="download">
  <div class="wrap split">
    <div>
      <h2>Get Lowdy</h2>
      <a class="button" href="{ZIP}">Download for Windows</a>
      <p class="state">A zip of about 7 MB, for 64&#8209;bit Windows 10 and 11.</p>
      <p class="state"><a href="{REPO}/blob/main/CHANGELOG.md">See what’s new in each version</a></p>
    </div>
    <ol class="steps">
      <li><b>Open the zip</b><span>Drag <b>lowdy-launcher.exe</b> out of it, then open it.</span></li>
      <li><b>Let Windows know it’s fine</b><span>Windows warns about programs it hasn’t seen much. Choose <b>More info</b>, then <b>Run anyway</b>. Only do this if you downloaded Lowdy here or from its GitHub page.</span></li>
      <li><b>Choose Install</b><span>Lowdy adds a shortcut to the Start menu. After that you can delete the download.</span></li>
    </ol>
  </div>
</section>

<section class="band more">
  <div class="wrap split">
    <div>
      <p class="kicker">Also from Lowdy</p>
      <h2>Play Roblox on all your accounts at once</h2>
      <p class="say">Lowdy for Roblox keeps your accounts in one encrypted place and starts as many as you like, in the same game or spread across servers.</p>
      <a class="button" href="roblox.html">See Lowdy for Roblox</a>
    </div>
    <a class="shot" href="roblox.html"><img loading="lazy" src="assets/rb-accounts.webp" width="1960" height="1218" alt="Lowdy for Roblox, showing nine accounts as cards, two of them selected and ready to launch into Blox Fruits."></a>
  </div>
</section>
''', '<link rel="stylesheet" href="assets/home.css">\n', '<script src="assets/home.js"></script>\n')

page("roblox", "Lowdy for Roblox: a multi-account manager for Windows",
  "Keep every Roblox account in one encrypted place, launch them together, follow friends, browse servers and rejoin by itself after a crash or a kick. Free for Windows.",
  f'''
<div class="hero">
{{{{top}}}}
<main id="main" class="wrap">
  <div class="pitch">
    <h1>All your Roblox accounts, one click away</h1>
    <div>
      <p class="lead">Lowdy keeps your accounts encrypted on your PC and starts as many as you like. Pick a game, a server or a friend to follow, and it takes everyone there.</p>
      <a class="button" href="{RB_DL}" data-latest>Download for Windows</a>
      <p class="state">Free, for Windows 10 and 11. <span data-version></span><a href="#download">How to install it</a></p>
    </div>
  </div>
</main>
<img class="window" src="assets/rb-accounts.webp" width="1960" height="1218" alt="The Lowdy window with nine Roblox accounts as cards. Two are selected, and the Launch button is ready to start them in Blox Fruits.">
</div>

<section class="band" id="features">
  <div class="wrap split">
    <div>
      <h2>Every account, at a glance</h2>
      <p class="say">See who is online, who is in a game and which game, their Robux, and whether a login has expired.</p>
      <ul class="points">
        <li><b>Add them the safe way</b><span>Log in through Roblox’s own page, so Lowdy never sees your password. Or paste a cookie, or bring everything over from Roblox Account Manager.</span></li>
        <li><b>Keep them tidy</b><span>Folders, tags, colors, favorites, nicknames and notes. Drag accounts into the order you like.</span></li>
        <li><b>Find one fast</b><span>Search names, tags and notes, or show only accounts that are in a game, online or expired.</span></li>
        <li><b>Open roblox.com as any account</b><span>In its own window, already signed in.</span></li>
      </ul>
    </div>
    <img loading="lazy" src="assets/rb-drawer.webp" width="1960" height="1218" alt="An account called Nova opened on the side, with its Robux, Premium, a Robux trend, a Play button, and fields for nickname, folder, tags and color.">
  </div>
</section>

<section class="band sky" id="launch">
  <div class="wrap">
    <h2>Launch them all, the way you want</h2>
    <p class="say">One bar understands place IDs, game links, private server links, share links and @usernames.</p>
    <ul class="points across">
      <li><b>Many at once</b><span>Run several Roblox windows side by side, each named after its account.</span></li>
      <li><b>Follow a friend</b><span>Type their @username and every account joins whatever server they’re in.</span></li>
      <li><b>Tidy windows</b><span>Arrange every Roblox window into a grid with one click.</span></li>
      <li><b>Presets</b><span>Save a group of accounts and a game, then start them all again later.</span></li>
    </ul>
  </div>
</section>

<section class="band day" id="servers">
  <div class="wrap">
    <div class="over">
      <h2>Choose the server, not just the game</h2>
      <p class="say">See every server with its players, ping and frame rate. Join one, join the emptiest one that fits everyone, or spread your accounts across different servers.</p>
    </div>
    <img loading="lazy" src="assets/rb-servers.webp" width="1960" height="1218" alt="The server browser for Blox Fruits, listing servers with player bars, ping, frame rate and a Join button for each.">
  </div>
</section>

<section class="band">
  <div class="wrap split flip">
    <img loading="lazy" src="assets/rb-sessions.webp" width="1960" height="1218" alt="The Sessions page: three accounts running, one rejoining, with uptime, rejoin count and an auto-rejoin switch for each.">
    <div>
      <h2>Back in the game by itself</h2>
      <p class="say">If a client closes, crashes, freezes or gets kicked, Lowdy starts it again and puts the account back where it was.</p>
      <ul class="points">
        <li><b>Spots disconnects</b><span>Error 277, kicks and frozen windows, using the account’s Roblox status.</span></li>
        <li><b>Tries a fresh server</b><span>If the old one keeps failing.</span></li>
        <li><b>Tells you</b><span>With a desktop notification, or in your Discord channel.</span></li>
      </ul>
    </div>
  </div>
</section>

<section class="band">
  <div class="wrap">
    <h2>Good to know</h2>
    <dl class="facts">
      <div><dt>Where are my accounts kept?</dt><dd>Only on your PC, in one encrypted file. Lock it with a master password or with your Windows account.</dd></div>
      <div><dt>Who gets my cookies?</dt><dd>Only roblox.com. Lowdy has no servers of its own, and no ads or tracking.</dd></div>
      <div><dt>Does it update itself?</dt><dd>Yes. It checks for a new version when it starts, and installs it while no Roblox windows are running. You can turn that off in Settings.</dd></div>
      <div><dt>Can I move to another PC?</dt><dd>Yes. Export a password-protected backup and restore it on the other PC.</dd></div>
      <div><dt>Is this allowed by Roblox?</dt><dd>Running several accounts and automation may go against Roblox’s Terms of Use. Use it at your own risk.</dd></div>
      <div><dt>Does it run on Mac or Linux?</dt><dd>There is no download for them, only for 64&#8209;bit Windows 10 and 11.</dd></div>
    </dl>
  </div>
</section>

<section class="band get" id="download">
  <div class="wrap split">
    <div>
      <h2>Get Lowdy for Roblox</h2>
      <a class="button" href="{RB_DL}" data-latest>Download for Windows</a>
      <p class="state">An installer for 64&#8209;bit Windows 10 and 11. <span data-version></span></p>
      <p class="state"><a href="{RB_REPO}/releases">See what’s new in each version</a></p>
    </div>
    <ol class="steps">
      <li><b>Open the installer</b><span>It’s called something like <b>Lowdy_1.1.0_x64-setup.exe</b>.</span></li>
      <li><b>Let Windows know it’s fine</b><span>Windows warns about programs it hasn’t seen much. Choose <b>More info</b>, then <b>Run anyway</b>. Only do this if you downloaded Lowdy here or from its GitHub page.</span></li>
      <li><b>Close Roblox, then open Lowdy</b><span>Choose how to lock your accounts, then add your first one. New versions arrive on their own from now on.</span></li>
    </ol>
  </div>
</section>
''', '<link rel="stylesheet" href="assets/home.css">\n', '<script src="assets/latest.js" defer></script>\n', roblox=True)

def doc(name, title, description, heading, intro, sections):
    toc = "".join(f'<a href="#{i}">{t}</a>' for i, t, _ in sections)
    body = "\n".join(f'<section id="{i}">\n<h2>{t}</h2>\n{b.strip()}\n</section>' for i, t, b in sections)
    page(name, title, description, f'''
<div class="page-head">
{{{{top}}}}
<div class="title wrap"><h1>{heading}</h1><p>{intro}</p></div>
</div>
<div class="doc wrap">
<nav class="toc" aria-label="On this page">{toc}</nav>
<main id="main">
{body}
</main>
</div>
''')

doc("help", "Help - Lowdy Launcher", "How to start a game, sign in, add mods and fix problems in Lowdy Launcher.",
  "Help", "How to get playing, and what to do when something goes wrong.", [
("install", "Install Lowdy", f'''
<ol>
<li><a href="{ZIP}">Download the zip</a> and open it.</li>
<li>Drag <code>lowdy-launcher.exe</code> out of the zip, for example to your desktop, and open it.</li>
<li>If Windows says it protected your PC, choose <b>More info</b>, then <b>Run anyway</b>. Only do this if the file came from lowdy.app or <a href="{REPO}">Lowdy’s GitHub page</a>.</li>
<li>Choose <b>Install</b>. Lowdy gets a shortcut in the Start menu, and you can delete the download.</li>
</ol>
<p>If you chose not to install it, you can still do that later in Settings.</p>
<h3>Updates</h3>
<p>Lowdy looks for a new version by itself and puts it in when you close it. To get it sooner, choose <b>Check now</b> in Settings, then <b>Restart</b>.</p>'''),
("start", "Start your first game", '''
<ol>
<li>Open Lowdy and choose <b>New instance</b>.</li>
<li>Give it a name and pick a version. The newest release is already selected.</li>
<li>Choose <b>Create</b>, then <b>Play</b>. Without an account the button says <b>Play demo</b>.</li>
</ol>
<p>The first start downloads the game and Java, which can take several minutes. After that it only downloads what is missing.</p>'''),
("sign-in", "Sign in", '''
<ol>
<li>Choose <b>Sign in</b> at the bottom left.</li>
<li>Choose <b>Sign in with browser</b>. Your browser opens a Microsoft page.</li>
<li>Sign in there with the account that owns Minecraft: Java Edition.</li>
<li>Go back to Lowdy. If the account has no player name yet, you can choose one now.</li>
</ol>
<p>You can also sign in with a code, for example on your phone: scan the picture, or open the address next to it and enter the code.</p>
<p>To add another account, select your player name at the bottom left. Each instance can use its own account, which you choose under <b>Edit</b>.</p>
<p>Only enter a code that your own copy of Lowdy is showing you. If someone sends you a code to enter, don’t: it would sign them in to your account.</p>'''),
("skin", "Change your skin, cape or name", '''
<ol>
<li>Select your player name at the bottom left, then <b>Skin and name</b>.</li>
<li>Choose a skin file, which is a PNG of 64 by 64 pixels. Drag the figure to see it from all sides.</li>
<li>Choose <b>Wear this skin</b>.</li>
</ol>
<p>Capes your account owns are listed there too. Minecraft lets you change your name once every 30 days. A running game shows a new skin after a restart.</p>'''),
("import", "Bring games from another launcher", '''
<p>Choose <b>Import</b> at the top left. Lowdy lists what it finds in Prism Launcher, MultiMC, ATLauncher, CurseForge and the Minecraft Launcher. Choose <b>Copy</b> next to one. The original stays where it is.</p>
<p>To open a modpack file, choose <b>Choose file</b> or drop it onto the window. To give one of yours to a friend, choose <b>More</b>, then <b>Export as modpack</b>.</p>'''),
("mods", "Add mods, packs and shaders", '''
<ol>
<li>Select an instance and choose <b>Mods and packs</b>.</li>
<li>Pick mods, resource packs or shaders, then search. Lowdy only lists what fits the instance’s Minecraft version and mod loader.</li>
<li>Choose <b>Add</b>. Other mods that it needs are added too.</li>
</ol>
<p>Mods need a mod loader: Fabric, Quilt, NeoForge or Forge. Choose one under <b>Edit</b>. A mod made for one usually doesn’t run on another, except that Quilt also runs most Fabric mods. Shaders also need a shader mod such as Iris. Turn resource packs and shaders on in the game’s own options.</p>
<p>Under <b>Installed</b> you can update, turn off or remove what you added. To add a file you already have, choose <b>Open folder</b> and put it there.</p>
<p>Modrinth works right away. CurseForge needs <a href="#curseforge">a key of your own</a>. Some CurseForge authors only allow downloads from its website, so those show <b>Open page</b> instead.</p>
<p>Mods can run any code on your computer, so only add ones you trust.</p>'''),
("curseforge", "Get a CurseForge key", '''
<p>It is free and you only do this once.</p>
<ol>
<li>In Lowdy, open the <b>CurseForge</b> tab and choose <b>Get a free key</b>.</li>
<li>Choose <b>Open key page</b>. It opens <a href="https://console.curseforge.com/#/api-keys">CurseForge’s key page</a>.</li>
<li>Log in there, or sign up. If it asks for an organization, type any name.</li>
<li>Copy the long key, paste it in Lowdy and choose <b>Save key</b>.</li>
</ol>
<p>Lowdy checks the key before it saves it, and stores it encrypted on your computer. Don’t share your key.</p>'''),
("modpacks", "Play a modpack", '''
<ol>
<li>Choose <b>Browse modpacks</b> at the top left.</li>
<li>Search, or use <b>Filters</b> to pick a Minecraft version and categories. Select a modpack to see its pictures and description.</li>
<li>Choose <b>Create</b>. The modpack becomes a new instance, so your other worlds aren’t touched.</li>
</ol>
<p>Lowdy sets up the mod loader that the modpack was made for.</p>
<p>Optional mods start turned off. If some files can only be downloaded from the CurseForge website, Lowdy lists them with links.</p>
<p>Large modpacks may need more memory than the default. You can raise it in Settings.</p>'''),
("server", "Run a server", '''
<ol>
<li>Choose <b>Servers</b> at the top left, then <b>New server</b>. To start from a modpack, choose <b>Browse server packs</b> instead.</li>
<li>Pick the kind. Paper is a good start: friends join with the normal game, and you can add plugins.</li>
<li>Read and accept the Minecraft EULA, then choose <b>Create</b> and <b>Start</b>.</li>
<li>Open <b>Players</b>, type a name and choose <b>Invite</b>. Only invited players can join, so add yourself too.</li>
</ol>
<p>Choose <b>Join</b> to start your own game and go straight in. You need an instance with the same Minecraft version, and the same mod loader if the server uses one.</p>
<h3>Let friends join from somewhere else</h3>
<p><b>Invite friends</b> shows the addresses. The second one works for anyone in your home network. For everyone else, either use a service such as <a href="https://playit.gg/">playit.gg</a>, or forward the server’s port in your router’s settings. Forwarding shows your friends your public IP address.</p>
<h3>Back up and restore the world</h3>
<p>Open <b>Backups</b>. Lowdy makes one every 6 hours while the server runs and keeps the last 10, which you can change under <b>Edit</b>. Backups you make yourself are never removed. They cover the world, not plugins or mods, and they are stored on the same computer, so copy important ones somewhere else.</p>
<p>The server stops when you close Lowdy. It saves the world first.</p>'''),
("problems", "Fix a problem", '''
<h3>The game crashes or won’t start</h3>
<p>Lowdy shows what probably went wrong. If that doesn’t help and you use mods, take out the newest one and try again. If you don’t, choose <b>More</b>, then <b>Repair</b>.</p>
<p>When someone is helping you, open <b>Log</b> and choose <b>Share log</b>. You get a link to send them. Anyone with the link can read the log.</p>
<h3>The game is slow or runs out of memory</h3>
<p>Change <b>Memory for the game</b> in Settings. Leave at least 2 to 4 GB for Windows itself.</p>
<h3>Windows warns about the program</h3>
<p>Windows shows “Windows protected your PC” for programs it doesn’t know. Check that you downloaded Lowdy from lowdy.app or its GitHub page before you continue. To be sure, compare the file’s SHA-256 with the one in <a href="https://github.com/IAmDrCat/Lowdy-launcher/blob/main/CHANGELOG.md">the list of changes</a>.</p>
<h3>Sign-in says the account doesn’t own the game</h3>
<p>Make sure you used the Microsoft account you bought Minecraft: Java Edition with.</p>
<h3>Something else</h3>
<p><a href="https://github.com/IAmDrCat/Lowdy-launcher/issues">Report it on GitHub</a>. Say what you did and what happened, and leave out codes, passwords and keys.</p>'''),
("files", "Find your files", '''
<p>Choose <b>Folder</b> in Lowdy to open an instance. Worlds are in <code>saves</code>, mods in <code>mods</code> and screenshots in <code>screenshots</code>.</p>
<p>Everything Lowdy stores is in <code>%LOCALAPPDATA%\\LowdyLauncher\\data</code>. To back up an instance, copy its folder while the game is closed.</p>
<p>Back up your worlds before you change an instance’s version. Minecraft converts worlds to the new version, and they may not open in the old one again.</p>'''),
("remove", "Remove Lowdy", '''
<p>In Windows, open <b>Settings</b>, <b>Apps</b>, <b>Installed apps</b>. Find Lowdy Launcher and choose <b>Uninstall</b>. Your worlds, instances and servers stay on your computer.</p>
<p>If you never installed it, delete <code>lowdy-launcher.exe</code>.</p>
<p>To delete your worlds and everything else too, also delete <code>%LOCALAPPDATA%\\LowdyLauncher</code>. Copy what you want to keep first.</p>'''),
])

doc("privacy", "Privacy - Lowdy Launcher", "What Lowdy Launcher stores on your computer, which services it connects to, and what this website collects.",
  "Privacy", "Lowdy has no servers of its own, no ads and no tracking. What it knows stays on your computer.", [
("stores", "What Lowdy stores", '''
<p>These stay on your computer:</p>
<ul>
<li>The player name, player ID and sign-in tokens of each account you add. On Windows they are encrypted for your Windows account.</li>
<li>Your settings and your lists of instances and servers.</li>
<li>Skins you used, so you can wear them again.</li>
<li>Your CurseForge API key, if you add one. It is encrypted like your sign-in.</li>
<li>The game, Java, and everything in your instances and servers, such as worlds, mods and backups.</li>
</ul>
<p>Lowdy never sees your Microsoft password. You type it on Microsoft’s page, in your own browser.</p>'''),
("connects", "What Lowdy connects to", '''
<ul>
<li><b>Microsoft and Xbox Live</b>, when you sign in and when a sign-in needs renewing.</li>
<li><b>Minecraft services</b>, to check that you own the game, to get your player name, skin and capes, and to change them when you ask.</li>
<li><b>Mojang</b>, to download the version list, the game and Java.</li>
<li><b>Fabric, Quilt, NeoForge, Forge or Paper</b>, only when an instance or server uses them.</li>
<li><b>Modrinth or CurseForge</b>, when you search for, add or update mods and packs. They receive your search words and the Minecraft version and mod loader. CurseForge also receives your API key. Pictures in the mod browser come from these two sites.</li>
<li><b>GitHub</b>, when Lowdy starts and every four hours after that, to see if there is a new version of Lowdy.</li>
<li><b>GitHub or GitLab</b>, when a modpack downloads some of its files from there.</li>
<li><b>mclo.gs</b>, only when you choose Share log. It receives the log, and anyone with the link can read it.</li>
</ul>
<p>As with any connection, these services can see your IP address. Their own privacy policies cover what they do with it. Minecraft itself, servers you run, and any mods or plugins you add, make connections that Lowdy doesn’t control.</p>'''),
("access", "How your Microsoft account is used", '''
<p>Lowdy asks for permission to sign you in to Xbox Live and to stay signed in. It uses that only to start Minecraft as you and to change your skin, cape or player name when you ask. It can’t read your email, files or contacts.</p>'''),
("delete", "How to remove your data", '''
<p>Choose <b>Sign out</b> in Lowdy to delete the saved sign-in from your computer. You can also remove Lowdy’s access in your Microsoft account, under the apps you’ve given access to.</p>
<p>To delete everything, follow <a href="help.html#remove">the steps to remove Lowdy</a>.</p>'''),
("website", "This website", '''
<p>lowdy.app sets no cookies and uses no analytics. The company that hosts the site may keep standard logs, which can include your IP address. The download comes from GitHub, which can see your IP address too.</p>'''),
("changes", "Changes to this page", '''
<p>If what Lowdy stores or connects to changes, this page will change with it. Last updated 17 December 2026.</p>'''),
])

page("404", "Page not found - Lowdy Launcher", "This page does not exist.", '''
<div class="page-head">
{{top}}
<main id="main" class="title wrap"><h1>There’s no page here</h1><p>The address may be mistyped, or the page has moved. <a href="index.html">Go to the home page</a> or <a href="help.html">look in the help</a>.</p></main>
</div>
''')
