import assert from "node:assert/strict";
import { test } from "node:test";

import { around, coloured, differs, parsed } from "./live/linux/desk.mjs";
import { holding, parted } from "./live/linux/record.mjs";

const SIZE = [8, 6];

function pixmap(paint) {
  const pixels = Buffer.alloc(SIZE[0] * SIZE[1] * 3);
  for (let y = 0; y < SIZE[1]; y += 1) for (let x = 0; x < SIZE[0]; x += 1) pixels.set(paint(x, y), (y * SIZE[0] + x) * 3);
  return parsed(Buffer.concat([Buffer.from(`P6\n${SIZE[0]} ${SIZE[1]}\n255\n`), pixels]));
}

test("a colour and a change are found where they are on a picture of the screen", () => {
  const plain = pixmap(() => [10, 10, 10]);
  const band = pixmap((x, y) => (x >= 2 && x < 5 && y === 3 ? [220, 40, 40] : [10, 10, 10]));
  const where = { left: 2, top: 3, width: 3, height: 1, count: 3 };
  assert.deepEqual(coloured(band, [0, 0, ...SIZE], [225, 35, 42]), where);
  assert.equal(coloured(band, [5, 0, 3, 6], [220, 40, 40]), null);
  assert.deepEqual(differs(plain, band), where);
  assert.equal(differs(band, band), null);
  assert.equal(around(band, [0, 0, 100, 100], () => true).count, 48, "a box past the screen is cut to it");
  assert.throws(() => parsed(Buffer.from("P6\n8 6\n255\n123")), /a whole picture/u);
});

test("a word is found in a kept message however it is written", () => {
  const word = "EREHT OLLEH";
  const bodies = [`x${word}y`, `[1,${[...Buffer.from(word)].join(",")},2]`, Buffer.from(`ab${word}c`).toString("base64"),
    Buffer.from(`a${word}c`).toString("base64"), Buffer.from(word).toString("base64"), Buffer.from(word).toString("hex"), "a\nb"];
  const record = Buffer.concat(bodies.map((body, at) => Buffer.from(`to-page script ${Buffer.byteLength(body)} n${at}\n${body}\n`)));
  const messages = parted(record);
  assert.deepEqual(messages.map(({ body }) => body.toString()), bodies);
  assert.deepEqual(holding(messages, word), [0, 1, 2, 3, 4, 5].map((at) => `to-page script n${at}`));
  assert.equal(parted(record.subarray(0, -1)).length, bodies.length - 1, "a message cut short is left out");
});
