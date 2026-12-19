// The menu's keys: arrows move between the machines, Enter opens one.
const entries = [...document.querySelectorAll("#menu .entry")];
document.getElementById("menu").addEventListener("keydown", (e) => {
  const i = entries.indexOf(document.activeElement);
  const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
  if (i < 0 || !step) return;
  e.preventDefault();
  entries[(i + step + entries.length) % entries.length].focus();
});
