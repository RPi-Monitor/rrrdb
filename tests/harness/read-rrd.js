#!/usr/bin/env node
/*
 * read-rrd.js — P51 harness: run the vendored javascriptrrd reader
 * (RPi-Monitor v2.13, tests/fixtures/javascriptrrd/) over one .rrd file and
 * print everything the reader parses, in a line-based `key=value` format
 * that is trivial to parse from Rust without any JSON dependency.
 *
 * Usage: node read-rrd.js <file.rrd>
 *
 * Output (stdout): one `key=value` per line. Doubles are printed with
 * String(v) (shortest round-trip representation); values the reader maps
 * to `undefined` (NaN and Inf both have exponent 0x7ff in getDoubleAt) are
 * printed as `NaN` — in RRD files, unknown data is stored as NaN.
 *
 * If the reader rejects the file (InvalidRRD), the message goes to stderr
 * as `error=<message>` and the exit code is 1.
 */

'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');

const file = process.argv[2];
if (!file) {
  console.error('usage: node read-rrd.js <file.rrd>');
  process.exit(2);
}

const fixturesDir = path.join(__dirname, '..', 'fixtures', 'javascriptrrd');

// binaryXHR.js calls document.write(...) at load time (IE vbscript shim):
// stub it, we never use the XMLHttpRequest loaders.
globalThis.document = { write: function () {} };

for (const f of ['binaryXHR.js', 'rrdFile.js']) {
  const code = fs.readFileSync(path.join(fixturesDir, f), 'utf8');
  vm.runInThisContext(code, { filename: f });
}

// BinaryFile reads one byte per character (charCodeAt & 0xFF): latin1 gives
// exactly that mapping from a Node Buffer.
const buf = fs.readFileSync(file);
const binStr = buf.toString('latin1');

function fmt(v) {
  if (v === undefined || v === null) return 'NaN';
  if (typeof v === 'number' && Number.isNaN(v)) return 'NaN';
  return String(v);
}

let rrd;
let bf;
try {
  bf = new BinaryFile(binStr);
  rrd = new RRDFile(bf);
} catch (e) {
  const msg = e && e.message ? e.message : String(e);
  console.error('error=' + msg);
  process.exit(1);
}

const h = rrd.rrd_header;
const out = [];
out.push('magic=' + bf.getCStringAt(0, 4));
out.push('version=' + bf.getCStringAt(4, 5));
out.push('float_align=' + h.float_align);
out.push('int_align=' + h.int_align);
out.push('int_width=' + h.int_width);
out.push('min_step=' + rrd.getMinStep());
out.push('last_update=' + rrd.getLastUpdate());
out.push('ds_cnt=' + rrd.getNrDSs());
const dsNames = rrd.getDSNames();
for (let i = 0; i < dsNames.length; i++) {
  const d = rrd.getDS(i);
  out.push('ds[' + i + '].name=' + d.getName());
  out.push('ds[' + i + '].type=' + d.getType());
  out.push('ds[' + i + '].min=' + fmt(d.getMin()));
  out.push('ds[' + i + '].max=' + fmt(d.getMax()));
}
out.push('rra_cnt=' + rrd.getNrRRAs());
for (let i = 0; i < rrd.getNrRRAs(); i++) {
  const info = rrd.getRRAInfo(i);
  const rra = rrd.getRRA(i);
  out.push('rra[' + i + '].cf=' + info.getCFName());
  out.push('rra[' + i + '].rows=' + info.getNrRows());
  out.push('rra[' + i + '].pdp_per_row=' + info.getPdpPerRow());
  out.push('rra[' + i + '].step=' + info.getStep());
  out.push('rra[' + i + '].cur_row=' + rra.cur_row);
  const nrRows = rra.getNrRows();
  const nrDs = rra.getNrDSs();
  for (let r = 0; r < nrRows; r++) {
    for (let d = 0; d < nrDs; d++) {
      out.push('rra[' + i + '].data[' + r + '][' + d + ']=' + fmt(rra.getEl(r, d)));
    }
  }
}
process.stdout.write(out.join('\n') + '\n');
