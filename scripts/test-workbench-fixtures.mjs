import test from 'node:test';
import assert from 'node:assert/strict';
import { interactionReply } from './workbench-fixtures.mjs';

const get = (path, method = 'GET', body = '') =>
  interactionReply({ method }, new URL(path, 'http://127.0.0.1'), body);

test('two rooms and two independently addressable components', () => {
  const route = '/api/v1/spatial/nearby';
  const tree = get(route + '/tree');
  const ids = get(route + '/refnos');
  const page = get(route + '?page=1&per_page=1');
  assert.equal(tree.match_revision, ids.match_revision);
  assert.equal(page.match_revision, ids.match_revision);
  assert.deepEqual(tree.rooms.map(r => r.room_num), ['A101', 'B202']);
  assert.equal(page.has_more, true);
  assert.deepEqual(tree.rooms.map(r => r.specs[0].others.by_noun[0].elements[0].refno), ids.refnos);
  assert.equal(get(route + '?page=2&per_page=1').results[0].refno, ids.refnos[1]);
});

test('tree and search agree about the selected pipe member', () => {
  const [a15] = get('/api/v1/search?query=A15').items;
  const branch = get('/api/v1/tree/ancestors?refno=' + a15.refno).refnos[1];
  assert.equal(get('/api/v1/tree/children?refno=' + branch).nodes[0].refno, a15.refno);
  const drawing = get('/api/mbd/v2/object/' + branch);
  assert.equal(drawing.branch_refno, branch);
  assert.ok(drawing.primitives.length > 0);
  const result = get('/api/v1/model/records', 'POST', JSON.stringify({ refno: branch }));
  assert.equal(result.items[0].refno, branch);
});

test('fixture never forwards mutation requests', () => {
  assert.equal(get('/api/v1/model/subtree', 'DELETE'), undefined);
  assert.equal(get('/api/v1/model/generate', 'POST'), undefined);
});
