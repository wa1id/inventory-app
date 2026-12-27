/**
 * Builds `household-v7.db`: a household SQLite written by today's own code
 * (src/db/migrations.ts and src/repositories), for the import tests.
 *
 * The app and its home-server left the repository after commit 65c185d, so
 * run this from the home-server directory (it has tsx) of a checkout of that
 * commit. Starting at the root of this checkout:
 *
 *   repo=$PWD && git worktree add ../inventory-rn 65c185d
 *   cd ../inventory-rn/home-server && npm ci && node --import tsx \
 *     "$repo/backend/modules/inventory/tests/fixtures/make_household.mts" \
 *     .. "$repo/backend/modules/inventory/tests/fixtures/household-v7.db"
 *
 * Arguments: the app's root and the output file. Ids are random each run;
 * the tests read them from the file, never hard-code them. Beside it,
 * `household-v2.db` gets only the first two migrations (no `kind` columns,
 * no drop zone, no photo sync columns) and a few rows.
 */
import { randomFillSync } from 'node:crypto';
import { rmSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';

const [appRoot, outPath] = process.argv.slice(2);
if (!appRoot || !outPath) {
  throw new Error('usage: make_household.mts <app root> <output .db>');
}
const root = resolve(appRoot);
const out = resolve(outPath);

const { configureRandomBytes } = await import(join(root, 'src/core/id.ts'));
const { MIGRATIONS, migrate } = await import(join(root, 'src/db/migrations.ts'));
const { openNodeDatabase } = await import(join(root, 'src/db/nodeDatabase.ts'));
const { createRepositories } = await import(join(root, 'src/db/repositories.ts'));

configureRandomBytes((count: number) => randomFillSync(new Uint8Array(count)));
for (const suffix of ['', '-wal', '-shm']) rmSync(out + suffix, { force: true });

const db = openNodeDatabase(out);
const version = await migrate(db);
const repos = createRepositories(db);

const garage = await repos.spaces.create({ name: 'Garage', icon: '🔧', color: '#E5484D' });
const attic = await repos.spaces.create({ name: 'Zolder', icon: '📦', color: '#5B8DEF' });

const tools = await repos.containers.create({ spaceId: garage.id, name: 'Gereedschap', visualType: 'box' });
const shelf = await repos.containers.create({ spaceId: garage.id, name: null, visualType: 'shelf' });
const winter = await repos.containers.create({ spaceId: attic.id, name: 'Winterkleren', visualType: 'crate' });

const drill = await repos.items.create({
  containerId: tools.id,
  name: 'Boormachine',
  category: 'Gereedschap',
  quantity: 1,
  notes: 'Met de blauwe koffer',
  tags: ['Werk', 'Elektrisch'],
  photo: { uri: 'file:///photos/drill.webp', thumbUri: 'file:///photos/drill-thumb.webp', width: 1600, height: 1200, byteSize: 245000 },
});
await repos.items.create({ containerId: tools.id, name: 'USB-C kabel', category: 'Kabels', quantity: 3, tags: ['werk'] });
await repos.items.create({ containerId: shelf.id, name: 'Verfborstels', quantity: 0 });
await repos.items.create({ containerId: winter.id, name: 'Sjaal', category: 'Kleren', tags: ['Winter', 'Café'] });
// A quick snap: no name yet, waiting in the drop zone.
const snap = await repos.items.create({
  containerId: 'drop-zone',
  photo: { uri: 'file:///photos/snap.jpg', width: 800, height: 600, byteSize: 90000 },
});

await repos.qr.createAndBind(tools.id);
await repos.qr.createAndBind(winter.id);

// The phone backup uploaded the drill's photo, not the snap's.
const drillPhoto = (await repos.items.getPhotos(drill.id))[0];
await db.runAsync('UPDATE item_photos SET remote_synced_at = ? WHERE id = ?', [Date.now(), drillPhoto.id]);

// One file, no WAL beside it.
await db.execAsync('PRAGMA journal_mode = DELETE');
await db.closeAsync();
console.log(`wrote ${out} (schema v${version}; snap item ${snap.id})`);

// Schema 2: an early phone that never updated.
const oldPath = join(dirname(out), 'household-v2.db');
for (const suffix of ['', '-wal', '-shm']) rmSync(oldPath + suffix, { force: true });
const old = openNodeDatabase(oldPath);
for (const migration of MIGRATIONS.slice(0, 2)) await old.execAsync(migration.up);
await old.execAsync('PRAGMA user_version = 2');
const t = 1735689600000; // 2025-01-01
await old.runAsync('INSERT INTO spaces (id, name, icon, color, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)', [
  '0f4b9a52-9a0e-4c55-8d0e-2d1f6f3b7a01', 'Kelder', 'cube', '#5B8DEF', t, t,
]);
await old.runAsync(
  'INSERT INTO containers (id, space_id, name, visual_type, short_code, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)',
  ['0f4b9a52-9a0e-4c55-8d0e-2d1f6f3b7a02', '0f4b9a52-9a0e-4c55-8d0e-2d1f6f3b7a01', 'Wijn', 'cabinet', 'CAB-W1JN', t, t],
);
await old.runAsync(
  'INSERT INTO items (id, container_id, name, category, quantity, notes, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)',
  ['0f4b9a52-9a0e-4c55-8d0e-2d1f6f3b7a03', '0f4b9a52-9a0e-4c55-8d0e-2d1f6f3b7a02', 'Rode wijn', 'Drank', 6, null, t, t],
);
await old.runAsync('INSERT INTO item_photos (id, item_id, uri, width, height, byte_size, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)', [
  '0f4b9a52-9a0e-4c55-8d0e-2d1f6f3b7a04', '0f4b9a52-9a0e-4c55-8d0e-2d1f6f3b7a03', 'file:///photos/wine.jpg', 640, 480, 50000, t,
]);
await old.execAsync('PRAGMA journal_mode = DELETE');
await old.closeAsync();
console.log(`wrote ${oldPath} (schema v2)`);
