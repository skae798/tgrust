import { expect, it } from 'vitest';
import { qrPath } from './qr';
it('produces only SVG geometry and bounds malformed matrices before allocating paths', () => {
  const rows = Array.from({ length: 29 }, () => '0'.repeat(29)); rows[4] = '00001' + '0'.repeat(24);
  expect(qrPath({ size: 29, rows })).toBe('M4 4h1v1h-1z');
  for (const code of [{ size: 0, rows: [] }, { size: 186, rows: [] }, { size: 29, rows: ['<script>'] }, { size: 29, rows: rows.map(() => '1'.repeat(28)) }]) expect(() => qrPath(code)).toThrow();
});
