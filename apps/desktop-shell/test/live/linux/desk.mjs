import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { waitUntil } from "../wait.mjs";

/** The screen, the keys and the pointer of the desk a run sits at, as a person has them: real key
 * and button events of the display server, and pictures of its whole screen. Nothing here reaches
 * into the app. `desk.sh` makes the desk. */
export const sway = process.env.CA_DESK === "sway";
const SHOT_BYTES_MAX = 64 * 1024 * 1024;
const BUTTONS = [272, 274, 273];
const NEAR = 24;
const DESK_MS = 15_000;

const run = (program, args, more = {}) => execFileSync(program, args, { maxBuffer: SHOT_BYTES_MAX, timeout: 60_000, ...more });
const words = (program, args) => run(program, args, { encoding: "utf8" });
const swaymsg = (...args) => run("swaymsg", ["--", ...args], { stdio: ["ignore", "ignore", "inherit"] });

/** sway has no keyboard and no pointer until they are plugged in, and gives a window neither keys
 * nor presses without them. `hand.c` is the pointer. */
let keyboard = null;
let hand = null;
const taken = [];
async function point(command) {
  const before = taken.length;
  if (command !== null) hand.stdin.write(`${command}\n`);
  await waitUntil(`the pointer's ${command ?? "start"}`, () => {
    assert.equal(hand.exitCode, null, "the pointer is plugged in");
    return taken.length > before;
  }, Boolean, DESK_MS);
}
export async function plug() {
  if (!sway) return;
  keyboard = spawn("wtype", ["-s", "300", "-k", "Shift_L", "-s", "86400000"], { stdio: "ignore" });
  hand = spawn(join(process.env.CA_TOOLS, "hand"), [], { stdio: ["pipe", "pipe", "inherit"] });
  createInterface({ input: hand.stdout }).on("line", (line) => taken.push(line));
  await point(null);
  const has = () => JSON.parse(words("swaymsg", ["-t", "get_seats", "-r"]))[0].devices.map(({ type: kind }) => kind);
  await waitUntil("a keyboard and a pointer at the desk", has, (kinds) => kinds.includes("keyboard") && kinds.includes("pointer"), DESK_MS);
}
export function unplug() {
  keyboard?.kill();
  hand?.kill();
}

/** Every window under a node of sway's tree. */
const below = (node) => [...(node.pid === undefined ? [] : [node]), ...[...(node.nodes ?? []), ...(node.floating_nodes ?? [])].flatMap(below)];
const tree = () => below(JSON.parse(words("swaymsg", ["-t", "get_tree", "-r"])));

/** The title and the number of each window of the app on screen. Input: the app's process id.
 * Output: the windows, a dialog among them. */
export function windows(pid) {
  if (sway) return tree().filter((node) => node.pid === pid).map((node) => ({ id: node.id, name: node.name }));
  let found = "";
  try {
    found = words("xdotool", ["search", "--all", "--onlyvisible", "--pid", String(pid), "--name", "."]);
  } catch {
    return [];
  }
  return found.trim().split("\n").filter(Boolean).map((id) => ({ id, name: words("xdotool", ["getwindowname", id]).trim() }));
}

/** Where the inside of a window is on the screen. Input: one of `windows`. Output: left, top, width
 * and height. */
export function inside({ id }) {
  if (sway) {
    const { rect, window_rect: inner } = tree().find((node) => node.id === id);
    return [rect.x + inner.x, rect.y + inner.y, inner.width, inner.height];
  }
  const told = words("xwininfo", ["-id", String(id)]);
  return ["Absolute upper-left X", "Absolute upper-left Y", "Width", "Height"].map((what) => Number(new RegExp(`${what}:\\s+(-?\\d+)`, "u").exec(told)[1]));
}

/** Where the page's top left corner is on the screen. Inputs: the app's process id and what the
 * app tells of its page's place. Output: the corner. */
export function corner(pid, place) {
  if (!sway) return [place.x + place.left, place.y + place.top];
  const window = tree().find((node) => node.pid === pid && node.name === "CrazyAgent");
  assert.ok(window, "the app's window is on sway's screen");
  const { rect, window_rect: inner, geometry } = window;
  return [rect.x + inner.x + place.left - geometry.x, rect.y + inner.y + place.top - geometry.y];
}

/** Moves the pointer. Input: a point of the screen. */
export async function move(at) {
  const [x, y] = at.map(Math.round);
  if (!sway) return run("xdotool", ["mousemove", "--sync", String(x), String(y)]);
  const { width, height } = JSON.parse(words("swaymsg", ["-t", "get_outputs", "-r"]))[0].rect;
  return point(`move ${x} ${y} ${width} ${height}`);
}

/** Presses a button at a point of the screen and lets go of it there. Inputs: the point and the
 * button, 1 for left or 3 for right. */
export async function click(at, number = 1) {
  await move(at);
  if (!sway) return run("xdotool", ["click", String(number)]);
  await point(`down ${BUTTONS[number - 1]}`);
  return point(`up ${BUTTONS[number - 1]}`);
}

/** Presses one key. Inputs: its XKB name and the modifiers held, by their short names. */
export function key(name, ...mods) {
  if (sway) run("wtype", ["-s", "60", ...mods.flatMap((mod) => ["-M", mod]), "-k", name, ...mods.flatMap((mod) => ["-m", mod])]);
  else run("xdotool", ["key", [...mods, name].join("+")]);
}

/** Types text key by key, a carriage return as Enter. Input: the text. */
export function type(text) {
  for (const [at, part] of text.split("\r").entries()) {
    if (at > 0) key("Return");
    if (part === "") continue;
    if (sway) run("wtype", ["-s", "60", "-d", "12", "--", part]);
    else run("xdotool", ["type", "--delay", "12", "--", part]);
  }
}

/** Keeps a picture of the whole screen. Input: the file. */
export const picture = (file) => run(sway ? "grim" : "import", sway ? [file] : ["-window", "root", file]);

/** Reads the whole screen. Output: its size and its pixels, three bytes each. */
export function screen() {
  return parsed(sway ? run("grim", ["-t", "ppm", "-"]) : run(join(process.env.CA_TOOLS, "eyes"), ["picture"]));
}

/** A binary portable pixmap's size and pixels. Input: its bytes. */
export function parsed(bytes) {
  const head = /^P6\s+(?:#[^\n]*\n\s*)*(\d+)\s+(\d+)\s+255\s/u.exec(bytes.subarray(0, 256).toString("latin1"));
  assert.ok(head, "a picture of the screen");
  const [width, height] = [Number(head[1]), Number(head[2])];
  const pixels = bytes.subarray(head[0].length);
  assert.equal(pixels.length, width * height * 3, "a whole picture");
  return { width, height, pixels };
}

/** The smallest box around the pixels a test takes. Inputs: a picture, the box of the screen that
 * is looked at, and the test of a pixel's place in the bytes. Output: the box as left, top, width
 * and height with how many were taken, or null for none. */
export function around({ width, height, pixels }, [x, y, w, h], takes) {
  let [left, top, right, bottom, count] = [Infinity, Infinity, -1, -1, 0];
  for (let row = Math.max(0, Math.floor(y)); row < Math.min(height, Math.ceil(y + h)); row += 1) {
    for (let column = Math.max(0, Math.floor(x)); column < Math.min(width, Math.ceil(x + w)); column += 1) {
      if (!takes((row * width + column) * 3, pixels)) continue;
      count += 1;
      left = Math.min(left, column);
      right = Math.max(right, column);
      top = Math.min(top, row);
      bottom = Math.max(bottom, row);
    }
  }
  return count === 0 ? null : { left, top, width: right - left + 1, height: bottom - top + 1, count };
}

/** Where a colour is on the screen. Inputs: a picture, the box looked at and the colour. Output:
 * as `around`. */
export const coloured = (shot, box, rgb) =>
  around(shot, box, (at, pixels) => rgb.every((side, band) => Math.abs(pixels[at + band] - side) <= NEAR));

/** What differs between two pictures. Inputs: the two and the box of the screen looked at, all of
 * it when left out. Output: as `around`. */
export function differs(before, after, box = [0, 0, after.width, after.height]) {
  assert.equal(before.pixels.length, after.pixels.length, "two pictures of one screen");
  return around(after, box, (at, pixels) => [0, 1, 2].some((band) => Math.abs(pixels[at + band] - before.pixels[at + band]) > NEAR));
}

/** Waits until a box of the screen stands still. Inputs: the box, all of the screen when left out,
 * and how many more pictures in a row are the same as the one before. Output: the last one. */
export function still(box, times = 2) {
  let last = null;
  let same = 0;
  return waitUntil("a screen that stands still", () => {
    const now = screen();
    same = last !== null && differs(last, now, box) === null ? same + 1 : 0;
    last = now;
    return same >= times ? now : null;
  }, Boolean, DESK_MS);
}

/** Keeps text on the desk's clipboard, as another program does, and reads it back. Input: the
 * text. */
export async function copy(text) {
  const [program, args, reads, more] = sway ? ["wl-copy", [], "wl-paste", ["-n"]] : ["xclip", ["-selection", "clipboard"], "xclip", ["-selection", "clipboard", "-o"]];
  const held = spawn(program, args, { stdio: ["pipe", "ignore", "ignore"], detached: true });
  held.stdin.end(text);
  held.unref();
  await waitUntil("the text on the clipboard", () => {
    try {
      return words(reads, more);
    } catch {
      return "";
    }
  }, (found) => found === text, DESK_MS);
}

/** Starts a program that mixes the windows, as every desktop has one, and with which alone GTK draws
 * a title bar of its own on X11. Output: what ends it. */
export async function mixWindows() {
  if (sway) return () => {};
  const mixer = spawn("xcompmgr", ["-n"], { stdio: "ignore" });
  await waitUntil("a program that mixes the windows", () => {
    try {
      run(join(process.env.CA_TOOLS, "eyes"), ["composited"]);
      return true;
    } catch {
      return false;
    }
  }, Boolean, DESK_MS);
  return () => mixer.kill();
}

/** Asks the desk to close the app's window: the key for it on X11, its own command on sway. */
export function closeWindow(pid) {
  if (!sway) return key("F4", "alt");
  const window = tree().find((node) => node.pid === pid && node.name === "CrazyAgent");
  return swaymsg(`[con_id=${window.id}]`, "kill");
}
