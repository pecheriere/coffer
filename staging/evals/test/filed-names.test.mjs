// What a reader of a reply is told of a purchase names the category coffer holds, so that a reply
// that names another is caught.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { filePurchases } from '../tasks/file-purchases.mjs';

const REPAIRS = { category: 'c1', name: 'Repairs', minor: -2_475 };

function told(state) {
  const bought = { id: 'p1', shop: 'Pinewhistle Hardware', category: 'c1', minor: -2_475 };
  const after = { purchases: [{ id: 'p1', ...state }], budget: 60_000 };
  return filePurchases.happened({ notes: { filing: [bought] }, after, events: [{ entity_id: 'p1' }] })[0];
}

test('a purchase filed right is told with the name of its category', () => {
  assert.match(told({ review: 'reviewed', splits: [REPAIRS] }), /: filed in "Repairs", its category, and reviewed\.$/);
});

test('a purchase filed wrong is told with the name of where it is', () => {
  const wrong = { ...REPAIRS, category: 'c2', name: 'Home insurance' };
  assert.match(told({ review: 'reviewed', splits: [wrong] }), /NOT filed as asked: it is in "Home insurance", reviewed\.$/);
  assert.match(told({ review: 'reviewed', splits: [] }), /NOT filed as asked: it is in no category, reviewed\.$/);
});
