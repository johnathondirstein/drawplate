/** Everything the home server asks the U1 for, in plain words. SECURITY.md lists the same paths. */
export const PRINTER_READS: readonly { words: string; paths: readonly string[] }[] = [
  { words: 'Printer status and bed height map', paths: ['/printer/objects/query'] },
  { words: 'Motor phase (TMC2240) and spool tags (RFID)', paths: ['/printer/objects/query'] },
  { words: 'The list of G-code files', paths: ['/server/files/list?root=gcodes'] },
  { words: 'A G-code file, to check it', paths: ['/server/files/gcodes/<job file>'] },
  { words: 'Camera pictures and live video', paths: ['/webcam/snapshot.jpg', '/webcam/stream.mjpg'] },
  { words: 'A picture of the touchscreen', paths: ['/screen/snapshot'] },
];
