const plants = [
  { name: "Aloe", spot: "Bedroom", every: 14, since: 3 },
  { name: "Basil", spot: "Kitchen", every: 2, since: 2 },
  { name: "Fern", spot: "Bathroom", every: 4, since: 3 },
  { name: "Mint", spot: "Kitchen", every: 3, since: 1 },
];

const daysLeft = ({ every, since }) => Math.max(0, every - since);

const thirstiestFirst = (all) => [...all].sort((a, b) => daysLeft(a) - daysLeft(b));

function nextWatering(plant) {
  const days = daysLeft(plant);
  if (days === 0) return "Water today";
  return days === 1 ? "Tomorrow" : `In ${days} days`;
}

function row(plant) {
  const line = document.createElement("tr");
  line.className = daysLeft(plant) === 0 ? "thirsty" : "";
  for (const words of [plant.name, plant.spot, nextWatering(plant)]) {
    const cell = document.createElement("td");
    cell.textContent = words;
    line.append(cell);
  }
  return line;
}

if (globalThis.document) {
  document.querySelector("#plants").append(...thirstiestFirst(plants).map(row));
} else {
  module.exports = { nextWatering, thirstiestFirst };
}
