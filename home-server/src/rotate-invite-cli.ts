import { randomFillSync } from 'node:crypto';
import { join } from 'node:path';

import { configureRandomBytes } from '../../src/core/id.ts';

import { openControlStore } from './control.ts';

/**
 * Issues a new household invite code and prints it once. The old code stops
 * working; paired devices and household data are untouched. Safe to run as a
 * compose exec while inventory-api is running (pairing reads the hash per call).
 */
configureRandomBytes((count) => randomFillSync(new Uint8Array(count)));

const dir = process.env.INVENTORY_DATA_DIR ?? './data';
const control = await openControlStore(join(dir, 'control.db'));
const created = control.bootstrapSecretToPrint;
const secret = created ?? (await control.rotateBootstrapSecret());
await control.close();

if (!secret) {
  console.error('No household found in control.db.');
  process.exit(1);
}
console.log('New household invite code (save this; it cannot be recovered):');
console.log(secret);
