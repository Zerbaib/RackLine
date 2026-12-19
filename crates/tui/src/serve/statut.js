// Page de statut RackLine : lit /api/statut.json et le redessine.
"use strict";

const $ = (id) => document.getElementById(id);

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined && text !== null) e.textContent = text;
  return e;
}

function pct(v) {
  return v === null || v === undefined ? "—" : v.toLocaleString("fr-FR", { maximumFractionDigits: 2 }) + " %";
}

function grade(v) {
  if (v === null || v === undefined) return "n";
  if (v >= 99.9) return "ok";
  if (v >= 95) return "w";
  return "b";
}

function duree(s) {
  if (s < 60) return s + " s";
  if (s < 3600) return Math.round(s / 60) + " min";
  const h = Math.floor(s / 3600), m = Math.round((s % 3600) / 60);
  return h + " h " + String(m).padStart(2, "0");
}

function heure(ts) {
  const d = new Date(ts * 1000);
  return d.toLocaleDateString("fr-FR", { day: "2-digit", month: "2-digit" }) + " · " +
    d.toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" });
}

const BANNIERE = {
  operationnel: "✓ Tous les services fonctionnent",
  panne: "✕ Tous les services sont hors ligne",
  inconnu: "État en cours de relevé…",
};

let genere = 0;

function bars(s) {
  const box = el("div", "bars");
  for (const j of s.jours) {
    const i = el("i", grade(j.disponibilite));
    i.dataset.date = j.date.split("-").reverse().join("/");
    i.dataset.info = j.verifications === 0 ? "aucune donnée"
      : pct(j.disponibilite) + (j.incidents ? " · " + j.incidents + " incident" + (j.incidents > 1 ? "s" : "") : "")
        + (j.latence_moy_ms !== null ? " · " + j.latence_moy_ms + " ms" : "");
    box.appendChild(i);
  }
  return box;
}

function draw(r) {
  genere = r.genere_a;
  document.title = r.titre;
  $("titre").textContent = r.titre;
  $("sous-titre").textContent = r.sous_titre;
  $("intervalle").textContent = "relevé toutes les " + r.intervalle_s + " s";
  $("version").textContent = "v" + r.version;
  const g = r.global;
  const b = $("banniere");
  b.className = "banner " + g.etat;
  b.textContent = g.etat === "degrade"
    ? "⚠ " + g.hors_ligne + " service" + (g.hors_ligne > 1 ? "s" : "") + " hors ligne, les autres fonctionnent"
    : BANNIERE[g.etat] || BANNIERE.inconnu;
  const enCours = r.incidents.filter((i) => i.en_cours);
  if (enCours.length) {
    b.appendChild(el("small", null, "depuis " + heure(Math.min(...enCours.map((i) => i.debut))).split(" · ")[1]));
  }

  const groupes = $("groupes");
  groupes.replaceChildren();
  for (const grp of r.groupes) {
    const box = el("div", "group");
    const h = el("h2", null, grp.nom);
    h.appendChild(el("span", null, grp.services.length + " service" + (grp.services.length > 1 ? "s" : "")));
    box.appendChild(h);
    for (const s of grp.services) {
      const row = el("div", "row");
      const top = el("div", "top");
      top.appendChild(el("span", "dot " + s.etat));
      top.appendChild(el("span", "name", s.nom));
      top.appendChild(el("span", "kind", s.type));
      if (s.etat === "hors_ligne" && s.raison) top.appendChild(el("span", "reason", s.raison));
      top.appendChild(el("span", "pct " + grade(s.disponibilite.periode), pct(s.disponibilite.periode)));
      top.appendChild(el("span", "lat", s.latence_ms !== null ? s.latence_ms + " ms" : "—"));
      row.appendChild(top);
      row.appendChild(bars(s));
      const scale = el("div", "scale");
      scale.appendChild(el("span", null, "il y a " + r.historique_jours + " jours"));
      scale.appendChild(el("span", null, "aujourd'hui"));
      row.appendChild(scale);
      box.appendChild(row);
    }
    groupes.appendChild(box);
  }
  if (!r.groupes.length) groupes.appendChild(el("p", "empty", "Aucun service publié pour l'instant."));

  const inc = $("incidents");
  inc.replaceChildren();
  const shown = r.incidents.slice(0, r.incidents_affiches);
  $("titre-incidents").hidden = $("incidents").hidden = r.incidents_affiches === 0;
  for (const i of shown) {
    const line = el("div");
    line.appendChild(el("time", null, heure(i.debut)));
    line.appendChild(el("span", "tag " + (i.en_cours ? "b" : "o"), i.en_cours ? "en cours" : "résolu"));
    const t = el("span");
    t.appendChild(el("b", null, i.nom));
    t.appendChild(document.createTextNode(" " + i.raison + (i.en_cours ? ", depuis " : ", pendant ") + duree(i.duree_s)));
    line.appendChild(t);
    inc.appendChild(line);
  }
  if (!shown.length) inc.appendChild(el("div", "empty", "Aucun incident sur la période."));
}

function age() {
  if (!genere) return;
  const s = Math.max(0, Math.round(Date.now() / 1000 - genere));
  $("maj").textContent = "mis à jour il y a " + duree(s);
}

async function refresh() {
  try {
    const r = await fetch("/api/statut.json", { cache: "no-store" });
    if (r.ok) draw(await r.json());
  } catch (e) {
    $("maj").textContent = "page de statut injoignable";
  }
  age();
}

document.addEventListener("mouseover", (e) => {
  const tip = $("tip");
  if (e.target.matches(".bars i")) {
    tip.replaceChildren(el("b", null, e.target.dataset.date), document.createTextNode(e.target.dataset.info));
    tip.style.display = "block";
  } else {
    tip.style.display = "none";
  }
});
document.addEventListener("mousemove", (e) => {
  const tip = $("tip");
  tip.style.left = Math.min(e.clientX + 12, window.innerWidth - tip.offsetWidth - 8) + "px";
  tip.style.top = (e.clientY - tip.offsetHeight - 12) + "px";
});

refresh();
setInterval(refresh, 30000);
setInterval(age, 1000);
