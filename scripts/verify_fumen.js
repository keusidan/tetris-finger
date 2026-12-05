'use strict';
// Checks `path` output with knewjade/tetris-fumen (the reference fumen library):
// every line decodes, every page's piece fits where it locks, and the last piece
// leaves an empty field (a perfect clear).
//
//   npm install --prefix scripts tetris-fumen@1.1.3
//   node scripts/verify_fumen.js output/path_unique.txt

const fs = require('fs');
const { decoder } = require('tetris-fumen');

const file = process.argv[2];
if (!file) {
    console.error('usage: node verify_fumen.js <path_unique.txt>');
    process.exit(2);
}
const lines = fs.readFileSync(file, 'utf8').split('\n').map((l) => l.trim()).filter((l) => l.length > 0);
let bad = 0;
lines.forEach((line, i) => {
    const fail = (why) => {
        bad += 1;
        if (bad <= 10) console.error(`line ${i + 1}: ${why}: ${line}`);
    };
    let pages;
    try {
        pages = decoder.decode(line);
    } catch (e) {
        return fail(`decode error (${e.message})`);
    }
    for (const page of pages) {
        if (!page.operation) return fail('page without a piece');
        if (!page.field.canLock(page.operation)) return fail('piece does not fit or floats');
    }
    const last = pages[pages.length - 1];
    const field = last.field.copy();
    field.fill(last.operation);
    field.clearLine();
    for (let y = 0; y < 23; y += 1) {
        for (let x = 0; x < 10; x += 1) {
            if (field.at(x, y) !== '_') return fail('not a perfect clear');
        }
    }
});
console.log(`${lines.length} fumens checked, ${bad} invalid`);
process.exit(bad === 0 && lines.length > 0 ? 0 : 1);
