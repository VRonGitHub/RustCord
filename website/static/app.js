// rustcord.app: picks the visitor's download, keeps the star count, donations and release
// numbers live, and runs the hero motion and the download page's Stable/Beta switch. Everything
// works without it.
(() => {
  const root = document.documentElement;
  const lang = root.lang || "en";
  const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
  root.classList.add("js");

  // ---------------------------------------------------------- the visitor's system
  const ua = navigator.userAgent;
  const platform = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || "";
  // iPadOS says it's a Mac; only its touch screen tells them apart.
  const mobile = /Android|iPhone|iPad|iPod/i.test(ua) || (/Mac/i.test(platform) && navigator.maxTouchPoints > 1);
  let os = "other";
  if (!mobile) {
    if (/Win/i.test(platform)) os = "windows";
    else if (/Mac/i.test(platform)) os = "macos";
    else if (/Linux|X11|CrOS|BSD/i.test(`${platform} ${ua}`)) os = "linux";
  }
  root.dataset.os = os;
  // ARM64 PCs: Linux browsers say aarch64; Chromium on Windows says "arm" when asked
  // (below, on the download page).
  let arm = /aarch64|arm64/i.test(`${platform} ${ua}`);

  const OS_KEY = { windows: "labelWindows", macos: "labelMacos", linux: "labelLinux", other: "labelOther" };
  for (const button of document.querySelectorAll("[data-download]")) {
    const label = button.querySelector("[data-download-label]");
    if (label && button.dataset[OS_KEY[os]]) label.textContent = button.dataset[OS_KEY[os]];
    // Windows and macOS get the file straight away, from GitHub. Linux has two ways to
    // install, so it goes to the download page, like phones and anything unknown.
    if (os === "windows") button.href = button.dataset.urlWindows;
    else if (os === "macos") button.href = button.dataset.urlMacos;
    else button.href = os === "linux" ? `${button.dataset.page}#linux` : button.dataset.page;
  }
  // A download shows nothing on the page itself, and a browser can hold one back without a
  // word, so a line under the button says what to do then.
  document.addEventListener("click", (event) => {
    const link = event.target.closest("[data-download], [data-asset]");
    if (!link || !/\/(releases\/)?download\/./.test(new URL(link.href).pathname)) return;
    const area = link.closest(".hero-actions, .cta-actions, .dl-body");
    const note = area && area.querySelector(".dl-started");
    if (!note) return;
    if (link.dataset.asset) link.after(note);
    note.hidden = false;
  });
  // "Also for …" lists the two other systems.
  for (const link of document.querySelectorAll(`[data-also="${os}"]`)) link.remove();

  // ---------------------------------------------------------- navigation
  const nav = document.querySelector(".nav");
  const onScroll = () => nav && nav.classList.toggle("scrolled", window.scrollY > 8);
  addEventListener("scroll", onScroll, { passive: true });
  onScroll();

  // <details> doesn't close by itself on an outside click or Escape.
  const picker = document.querySelector(".lang");
  if (picker) {
    document.addEventListener("click", (event) => {
      if (picker.open && !picker.contains(event.target)) picker.open = false;
    });
    picker.addEventListener("keydown", (event) => {
      if (event.key !== "Escape" || !picker.open) return;
      picker.open = false;
      picker.querySelector("summary").focus();
    });
    picker.addEventListener("focusout", (event) => {
      if (event.relatedTarget && !picker.contains(event.relatedTarget)) picker.open = false;
    });
  }

  // ---------------------------------------------------------- live star count
  const numbers = new Intl.NumberFormat(lang);
  const starLink = document.querySelector(".nav-stars");
  const starCount = document.querySelector("[data-stars]");
  let shownStars = starCount ? Number(starCount.textContent.replace(/\D/g, "")) : 0;

  function showStars(target) {
    if (!starCount || !Number.isInteger(target) || target === shownStars) return;
    const from = shownStars;
    shownStars = target;
    if (starLink && starLink.dataset.starsLabel) {
      starLink.setAttribute("aria-label", starLink.dataset.starsLabel.replace("{stars}", numbers.format(target)));
    }
    if (reducedMotion.matches) {
      starCount.textContent = numbers.format(target);
      return;
    }
    // Count up (or down) over most of a second, easing out.
    const start = performance.now();
    const step = (now) => {
      const t = Math.min(1, (now - start) / 900);
      const eased = 1 - (1 - t) ** 3;
      starCount.textContent = numbers.format(Math.round(from + (target - from) * eased));
      if (t < 1) requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
    starCount.classList.remove("bump");
    void starCount.offsetWidth;
    starCount.classList.add("bump");
  }

  function refreshStars() {
    fetch("/api/stars")
      .then((response) => (response.ok ? response.json() : null))
      .then((data) => {
        if (!data || !Number.isInteger(data.stars)) return;
        // A cached count from a few hours ago never moves the counter backwards.
        if (data.current || data.stars > shownStars) showStars(data.stars);
      })
      .catch(() => {});
  }
  if (starCount) {
    refreshStars();
    setInterval(() => document.visibilityState === "visible" && refreshStars(), 5 * 60 * 1000);
  }

  // ---------------------------------------------------------- live donations
  // The donate page's numbers and lists come from the build; ask for the newest ones, also when
  // the visitor comes back from donating.
  const goal = document.querySelector(".goal[data-count]");
  if (goal) {
    let shown = Number(goal.dataset.count);
    let asked = 0;

    const listed = (name, amount) => {
      const item = document.createElement("li");
      const label = document.createElement("bdi");
      label.textContent = name;
      if (!amount) return item.append(label), item;
      const strong = document.createElement("b");
      const sum = document.createElement("span");
      strong.append(label);
      sum.textContent = amount;
      item.append(strong, " ", sum);
      return item;
    };

    // What the total covers by now, on the bar and in the list of costs.
    const showCosts = (total, money) => {
      for (const part of document.querySelectorAll(".goal-month, .goal-mark, .cost")) {
        const from = Number(part.dataset.from);
        const to = Number(part.dataset.to);
        part.classList.toggle("is-covered", total >= to);
        part.classList.toggle("is-next", total >= from && total < to);
        const state = part.querySelector(".cost-state");
        if (!state) continue;
        const { open, month } = part.dataset;
        if (total >= to) state.textContent = part.parentElement.dataset.covered;
        else if (month) state.textContent = open.replace("{done}", Math.max(0, Math.floor((total - from) / month)));
        else state.textContent = total < from ? "" : open.replace("{amount}", money(to - total));
      }
    };

    const showDonations = (given) => {
      const money = (amount) =>
        new Intl.NumberFormat(lang, {
          style: "currency",
          currency: given.currency,
          currencyDisplay: "narrowSymbol",
          minimumFractionDigits: Number.isInteger(amount) ? 0 : 2,
        }).format(amount);
      shown = given.count;
      goal.querySelector("strong").textContent = money(given.total);
      const bar = goal.querySelector("progress");
      bar.value = Math.min(given.total, bar.max);
      showCosts(given.total, money);
      // (Without any name the page was built without these lists.)
      const donors = document.querySelector(".donate-names");
      if (!donors) return;
      donors.querySelector(".donors-top").replaceChildren(...given.top.map((one) => listed(one.name, money(one.amount))));
      donors.querySelector(".donors").replaceChildren(...given.names.map((name) => listed(name)));
      const unnamed = donors.querySelector(".donate-unnamed");
      unnamed.textContent = unnamed.dataset.text.replace("{count}", given.unnamed);
      unnamed.hidden = !given.unnamed;
    };

    const refreshDonations = () => {
      if (document.visibilityState !== "visible" || Date.now() - asked < 20 * 1000) return;
      asked = Date.now();
      fetch("/api/donations", { cache: "no-cache" })
        .then((response) => (response.ok ? response.json() : null))
        // An older copy never takes a donation off the page again.
        .then((given) => given && given.count > shown && showDonations(given))
        .catch(() => {});
    };
    refreshDonations();
    setInterval(refreshDonations, 60 * 1000);
    document.addEventListener("visibilitychange", refreshDonations);
    window.addEventListener("pageshow", refreshDonations);
  }

  // ---------------------------------------------------------- reveal on scroll
  const reveals = document.querySelectorAll(".reveal");
  if ("IntersectionObserver" in window && !reducedMotion.matches) {
    const seen = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          entry.target.classList.add("seen");
          seen.unobserve(entry.target);
        }
      },
      { rootMargin: "0px 0px -8% 0px" },
    );
    reveals.forEach((element) => seen.observe(element));
  } else {
    reveals.forEach((element) => element.classList.add("seen"));
  }

  // ---------------------------------------------------------- hero motion
  const hero = document.querySelector(".hero");
  const field = document.querySelector(".hero-float");
  if (hero && field && "IntersectionObserver" in window) {
    const finePointer = matchMedia("(pointer: fine)");
    let visible = false;
    let frame = 0;
    let pointer = null;
    const canMove = () => visible && document.visibilityState === "visible" && !reducedMotion.matches;
    const reset = () => {
      pointer = null;
      field.style.setProperty("--px", "0px");
      field.style.setProperty("--py", "0px");
    };
    const update = () => {
      field.style.setProperty("--motion", canMove() ? "running" : "paused");
      field.style.setProperty("--parallax", canMove() && finePointer.matches ? "0.7s" : "0s");
      if (!canMove()) reset();
    };
    new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting;
      update();
    }).observe(field);
    hero.addEventListener("pointermove", (event) => {
      if (!canMove() || !finePointer.matches) return;
      pointer = { x: event.clientX, y: event.clientY };
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        if (!pointer) return;
        const box = hero.getBoundingClientRect();
        field.style.setProperty("--px", `${(((pointer.x - box.left) / box.width - 0.5) * 36).toFixed(1)}px`);
        field.style.setProperty("--py", `${(((pointer.y - box.top) / box.height - 0.5) * 28).toFixed(1)}px`);
      });
    });
    hero.addEventListener("pointerleave", reset);
    document.addEventListener("visibilitychange", update);
    reducedMotion.addEventListener("change", update);
    update();
  }

  // ---------------------------------------------------------- newest release
  // Other pages show the newest full release as it was at build time; when GitHub has a
  // newer one, its numbers replace them.
  const page = document.getElementById("dl");
  if (!page && document.querySelector("[data-version], [data-tag], [data-file], [data-changelog]")) {
    fetch("/api/releases")
      .then((response) => (response.ok ? response.json() : null))
      .then((fresh) => {
        if (fresh) addNewReleases(fresh);
        const release = fresh && fresh.stable;
        if (!release || !/^v\d+\.\d+\.\d+$/.test(release.tag) || !release.files) return;
        for (const button of document.querySelectorAll("[data-download]")) {
          const name = release.files[os];
          if ((os === "windows" || os === "macos") && typeof name === "string") {
            button.href = `https://github.com/VRonGitHub/RustCord/releases/download/${release.tag}/${name}`;
          }
        }
        const tags = [...document.querySelectorAll("[data-tag]")];
        const versions = [...document.querySelectorAll("[data-version]")];
        if (tags.every((e) => e.textContent === release.tag) && versions.every((e) => e.textContent === release.version)) return;
        for (const element of versions) element.textContent = release.version;
        for (const element of tags) element.textContent = release.tag;
        for (const element of document.querySelectorAll("[data-file]")) {
          const name = release.files[element.dataset.file];
          if (typeof name === "string") element.textContent = name;
        }
        // The checksums shown are the built release's.
        for (const element of document.querySelectorAll("[data-build-only]")) element.hidden = true;
      })
      .catch(() => {});
  }

  // ---------------------------------------------------------- changelog
  // The home page's changelog is the releases feed at build time. A release published
  // since then goes on top, with a link to its notes, until the next build has it whole.
  function addNewReleases(fresh) {
    const list = document.querySelector("[data-changelog]");
    const template = document.getElementById("release-template");
    if (!list || !template) return;
    const limit = list.children.length;
    const newest = list.firstElementChild ? list.firstElementChild.dataset.published : "";
    const dates = new Intl.DateTimeFormat(lang, { year: "numeric", month: "short", day: "numeric", timeZone: "UTC" });
    const found = [fresh.stable, fresh.beta].filter(
      (release, i, all) =>
        release &&
        /^v\d+\.\d+\.\d+(-beta\.\d+)?$/.test(release.tag) &&
        typeof release.published === "string" &&
        release.published > newest &&
        !list.querySelector(`[data-release="${release.tag}"]`) &&
        all.findIndex((other) => other && other.tag === release.tag) === i,
    );
    found.sort((a, b) => (a.published < b.published ? -1 : 1));
    for (const release of found) {
      const item = template.content.firstElementChild.cloneNode(true);
      item.dataset.release = release.tag;
      item.dataset.published = release.published;
      const time = item.querySelector("time");
      time.dateTime = release.published;
      time.textContent = dates.format(new Date(release.published));
      item.querySelector("code").textContent = release.tag;
      item.querySelector(".release-title").textContent = release.version.replace(/-beta\.(\d+)$/, " Beta $1");
      item.querySelector(".release-notes").href = `https://github.com/VRonGitHub/RustCord/releases/tag/${release.tag}`;
      item.querySelector(release.prerelease ? ".tag-latest" : ".tag-beta").remove();
      item.classList.add(release.prerelease ? "is-beta" : "is-latest");
      if (!release.prerelease) {
        // The new full release is the latest, and its notes cover its betas.
        for (const old of list.querySelectorAll(".is-latest")) {
          old.classList.remove("is-latest");
          const tag = old.querySelector(".tag-latest");
          if (tag) tag.remove();
        }
        for (const old of list.querySelectorAll(`[data-release^="${release.tag}-beta."]`)) old.remove();
      }
      list.prepend(item);
    }
    while (list.children.length > limit) list.lastElementChild.remove();
  }

  // ---------------------------------------------------------- download page
  if (!page) return;

  // The visitor's system first, marked.
  const current = document.getElementById(os);
  if (current && current.classList.contains("dl-os")) {
    current.classList.add("is-current");
    current.parentElement.prepend(current);
  }

  let data = null;
  try {
    data = JSON.parse(page.dataset.releases);
  } catch {}
  const tabs = [...page.querySelectorAll(".channels button")];
  const label = page.querySelector("[data-release-label]");
  const link = page.querySelector("[data-release-link]");
  const ago = new Intl.RelativeTimeFormat(lang, { numeric: "auto" });

  function age(iso) {
    const minutes = Math.max(1, Math.round((Date.now() - Date.parse(iso)) / 60000));
    if (minutes < 60) return ago.format(-minutes, "minute");
    const hours = Math.round(minutes / 60);
    if (hours < 48) return ago.format(-hours, "hour");
    return ago.format(-Math.round(hours / 24), "day");
  }

  function readChannel() {
    return new URLSearchParams(location.search).get("channel") === "beta" ? "beta" : "stable";
  }

  function show(channel) {
    page.dataset.channel = channel;
    for (const tab of tabs) {
      const selected = tab.dataset.channel === channel;
      tab.setAttribute("aria-selected", String(selected));
      tab.tabIndex = selected ? 0 : -1;
    }
    const query = channel === "beta" ? "?channel=beta" : "";
    // Straight to the file on GitHub when the page knows it, so a download never waits on
    // a Function; /download/<os> otherwise.
    const known = data && (data[channel] || data.stable);
    for (const card of page.querySelectorAll("[data-asset]")) {
      const name = known && known.files && known.files[card.dataset.asset];
      card.href = typeof name === "string" && /^v[\d.]+(-beta\.\d+)?$/.test(known.tag)
        ? `https://github.com/VRonGitHub/RustCord/releases/download/${known.tag}/${name}`
        : `/download/${card.dataset.asset}${query}`;
      // No card for a file the release doesn't have (ARM64 before 0.4.53 Beta 1).
      if (known && known.files) card.hidden = typeof name !== "string";
    }
    // Where this release has no ARM64 file and the beta has one, a line points to it.
    const has = (release, asset) => Boolean(release && release.files && typeof release.files[asset] === "string");
    for (const note of page.querySelectorAll("[data-arm-note]")) {
      note.hidden = !data || has(known, note.dataset.armNote) || !has(data.beta, note.dataset.armNote);
    }
    // The visitor's own file stands out: the ARM64 one on an ARM64 PC, if there is one.
    for (const section of page.querySelectorAll(".dl-os")) {
      const cards = [...section.querySelectorAll(".dl-card[data-asset]")].filter((card) => !card.hidden);
      const pick = (arm && cards.find((card) => card.classList.contains("dl-card-arm"))) || cards.find((card) => !card.classList.contains("dl-card-arm"));
      for (const card of cards) card.classList.toggle("is-pick", card === pick);
    }
    // The language menu keeps the channel.
    for (const other of document.querySelectorAll(".lang-menu a")) {
      const url = new URL(other.href);
      url.search = query;
      other.href = url.pathname + url.search;
    }
    if (!data || !data.stable) {
      label.textContent = page.dataset.textUnavailable;
      link.href = "https://github.com/VRonGitHub/RustCord/releases";
      return;
    }
    const release = data[channel] || data.stable;
    for (const element of page.querySelectorAll("[data-version]")) element.textContent = release.version;
    for (const element of page.querySelectorAll("[data-tag]")) element.textContent = release.tag;
    for (const element of page.querySelectorAll("[data-file]")) {
      const name = release.files && release.files[element.dataset.file];
      if (typeof name === "string") element.textContent = name;
    }
    link.href = `https://github.com/VRonGitHub/RustCord/releases/tag/${release.tag}`;
    if (channel === "stable") label.textContent = release.tag;
    else if (!release.prerelease) label.textContent = page.dataset.textNoBeta.replace("{tag}", release.tag);
    else label.textContent = page.dataset.textBetaAge.replace("{tag}", release.tag).replace("{age}", release.published ? age(release.published) : "");
  }

  for (const tab of tabs) {
    tab.addEventListener("click", () => {
      const channel = tab.dataset.channel;
      const url = new URL(location.href);
      if (channel === "beta") url.searchParams.set("channel", "beta");
      else url.searchParams.delete("channel");
      history.replaceState(null, "", url);
      show(channel);
    });
    tab.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      // Two tabs: either arrow moves to the other one; Enter or Space picks it.
      tabs.find((other) => other !== tab).focus();
    });
  }
  show(readChannel());

  // "in the beta": switch to it here rather than load the page again.
  for (const link of page.querySelectorAll("[data-arm-note] a")) {
    link.addEventListener("click", (event) => {
      const beta = tabs.find((tab) => tab.dataset.channel === "beta");
      if (!beta) return;
      event.preventDefault();
      beta.click();
    });
  }
  if (!arm && os === "windows" && navigator.userAgentData && navigator.userAgentData.getHighEntropyValues) {
    navigator.userAgentData
      .getHighEntropyValues(["architecture"])
      .then((values) => {
        if (values.architecture !== "arm") return;
        arm = true;
        show(page.dataset.channel);
      })
      .catch(() => {});
  }

  // The numbers in the page come from the build; ask for the newest ones.
  fetch("/api/releases")
    .then((response) => (response.ok ? response.json() : null))
    .then((fresh) => {
      if (!fresh || !fresh.stable || !/^v\d+\.\d+\.\d+$/.test(fresh.stable.tag)) return;
      data = fresh;
      show(page.dataset.channel);
    })
    .catch(() => {});

  // Copy buttons on the terminal lines.
  for (const button of page.querySelectorAll(".copy")) {
    button.addEventListener("click", () => {
      const code = button.parentElement.querySelector("code");
      if (!code || !navigator.clipboard) return;
      navigator.clipboard.writeText(code.textContent.trim()).then(() => {
        button.classList.add("done");
        button.setAttribute("aria-label", page.dataset.textCopied);
        const icon = button.querySelector("use");
        const show = (name) => icon.setAttribute("href", icon.getAttribute("href").replace(/#.*/, `#${name}`));
        show("check");
        clearTimeout(button.reset);
        button.reset = setTimeout(() => {
          button.classList.remove("done");
          button.setAttribute("aria-label", page.dataset.textCopy);
          show("copy");
        }, 1600);
      });
    });
  }
})();
