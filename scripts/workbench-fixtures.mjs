// Deterministic responses for the local workbench and HTTP contract tests.
import { readFileSync } from 'node:fs';

const branch = '24381_145018';
const box = { min: [0, 0, 0], max: [100, 100, 100] };
const node = (refno, noun, name, owner, children_count, order) => ({
  refno, noun, name, owner, order, children_count, op: 0, dbnum: 7997,
});
const root = node('24381_1', 'SITE', '/UX-SITE', '24381_0', 2, 0);
const pipe = node(branch, 'BRAN', '/PL-101/B1', root.refno, 2, 0);
const pump = node('24381_150000', 'EQUI', '/PUMP-201', root.refno, 0, 1);
const parts = [
  node('24381_145019', 'ELBO', 'A15', branch, 0, 0),
  node('24381_145020', 'VALV', 'A16', branch, 0, 1),
];
const ids = parts.map(n => n.refno);
const drawing = new URL('../crates/plant-ui-app/tests/fixtures/mbd-24381-145018.json', import.meta.url);
const records = new URL('../crates/plant-ui-app/src/fixtures/pipe26229-member-records.json', import.meta.url);

export function interactionReply(req, url, body = '') {
  const path = url.pathname;
  const query = url.searchParams;
  const source = query.get('source') || 'direct';
  const refno = (query.get('refno') || '').replace('/', '_');
  const tree = nodes => ({ source, project: 'FAKE', mdb: '/ALL', nodes });
  const version = { match_revision: 'ui-fixed-v1', total_count: 2 };
  if (req.method === 'POST' && path === '/api/v1/element/attributes') {
    return { source: 'e3d-io', complete: true, attributes: [{ name: 'NAME', value_type: 'STRING', display: 'UX' }] };
  }
  if (req.method === 'POST' && path === '/api/v1/model/records') {
    const sample = JSON.parse(readFileSync(records, 'utf8')).flat();
    const requested = [branch, ...ids, pump.refno].find(id =>
      body.includes(id) || body.includes(id.replace('_', '/')));
    const items = requested ? [{ ...sample[0], refno: requested, owner: branch }] : [];
    return { source: 'model-memory', dbnum: 7997, items, next_cursor: null };
  }
  if (req.method !== 'GET') return undefined;
  switch (path) {
    case '/api/v1/health':
      return { project: 'FAKE', namespace: 'fake', mdb: '/ALL', version: 'ui-fixture',
        build_id: 'ui-fixed-v1', worker_alive: true, data_face: 'ingest', started_at: '2026-01-01T00:00:00Z' };
    case '/api/v1/tree/roots':
      return tree(query.get('nouns') === 'GPWL' ? [] : [root]);
    case '/api/v1/tree/children':
      return tree(refno === root.refno ? [pipe, pump] : refno === branch ? parts : []);
    case '/api/v1/tree/ancestors':
      return { source, refnos: ids.includes(refno) ? [refno, branch, root.refno] : [refno, root.refno],
        secondary_parents: [] };
    case '/api/v1/search': {
      const term = (query.get('query') || '').toLowerCase();
      return { items: [root, pipe, pump, ...parts].filter(n => n.name.toLowerCase().includes(term)) };
    }
    case '/api/v1/spatial/nearby': {
      const perPage = Number(query.get('per_page') || 100);
      const start = Math.max(0, Number(query.get('page') || 1) - 1) * perPage;
      return { ...version, center: { x: 0, y: 0, z: 0 }, coverage: 'global-tree',
        has_more: start + perPage < parts.length,
        results: parts.slice(start, start + perPage).map(p => ({ ...p, distance: 1, spec_value: 1, aabb: box })) };
    }
    case '/api/v1/spatial/nearby/refnos':
      return { ...version, refnos: ids, truncated_results: false };
    case '/api/v1/spatial/nearby/tree':
      return { ...version, tree_revision: 'ui-tree-v1', room_intersections: 'complete',
        total_tube_count: 0, leaves_inline: true, leaf_count: 2,
        rooms: parts.map((p, i) => ({ refno: '24381_' + (140000 + i), room_num: i ? 'B202' : 'A101', count: 1,
          specs: [{ spec_value: 1, count: 1, others: { count: 1, by_noun: [{
            noun: p.noun, count: 1, min_distance: 1, elements: [{ refno: p.refno, noun: p.noun, distance: 1 }],
          }] } }] })) };
    case '/api/mbd/v2/object/24381_145018':
      return JSON.parse(readFileSync(drawing, 'utf8'));
    case '/api/v1/spatial/rooms':
      return { rooms: [] };
    default:
      return undefined;
  }
}
