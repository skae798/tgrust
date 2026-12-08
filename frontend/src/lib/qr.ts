import type { LoginQr } from './generated/LoginQr';

// Build SVG geometry only. Incoming data is never parsed as markup or a URI.
export function qrPath(code: LoginQr): string {
  const { size, rows } = code;
  if (!Number.isInteger(size) || size < 29 || size > 185 || rows.length !== size || rows.some((row) => row.length !== size || !/^[01]+$/.test(row))) throw new Error('Некорректный QR-код');
  const path: string[] = [];
  rows.forEach((row, y) => { for (let x = 0; x < size; x++) if (row[x] === '1') path.push(`M${x} ${y}h1v1h-1z`); });
  return path.join('');
}
