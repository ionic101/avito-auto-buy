import test from 'node:test';
import assert from 'node:assert/strict';
import { sortTasks, canMoveTask, holdsQueue } from './taskOrder.js';

const time = '2026-11-16T10:00:00Z';
const task = (id, position, extra = {}) => ({
  id, position, scheduledAt: time, status: 'pending', createdAt: time, ...extra,
});

test('time and saved position determine order, archives stay below future tasks', () => {
  const tasks = [task('b', 1), task('archive', 0, { archived: true, status: 'paid', scheduledAt: '2025-01-01' }),
    task('later', 0, { scheduledAt: '2026-11-16T11:00:00Z' }), task('a', 0)];
  assert.deepEqual(sortTasks(tasks).map((t) => t.id), ['a', 'b', 'later', 'archive']);
  assert.equal(tasks[0].id, 'b', 'sorting must not mutate React state');
});

test('dragging is limited to contiguous pending items of the same time', () => {
  const tasks = [task('a', 0), task('b', 1), task('c', 2),
    task('later', 0, { scheduledAt: '2026-11-16T10:00:01Z' })];
  assert.equal(canMoveTask(tasks, 'c', 'a'), true);
  assert.equal(canMoveTask(tasks, 'a', 'later'), false);
  assert.equal(canMoveTask(tasks, 'a', 'a'), false);
  assert.equal(canMoveTask(tasks, 'missing', 'a'), false);
  tasks[1].status = 'running';
  assert.equal(canMoveTask(tasks, 'a', 'c'), false);
  tasks[1].status = 'pending';
  tasks[1].archived = true;
  tasks[1].status = 'paid';
  assert.equal(canMoveTask(tasks, 'a', 'b'), false);
});

test('a passed queue remains occupied until payment is confirmed', () => {
  assert.equal(holdsQueue({ queueState: 'passedQueue' }), true);
  assert.equal(holdsQueue({ queueState: 'payment_unconfirmed' }), true);
  assert.equal(holdsQueue({ queueState: 'inQueueLowPurchaseChance' }), false);
});

test('finished cards stay in the active list until the backend archives them on restart', () => {
  const paid = task('paid', 0, { status: 'paid', archived: false });
  const failed = task('error', 1, { status: 'error', archived: false });
  assert.equal(sortTasks([paid, failed]).filter((t) => !t.archived).length, 2);
  const restored = [paid, failed].map((t) => ({ ...t, archived: true }));
  assert.equal(sortTasks(restored).filter((t) => t.archived).length, 2);
});
