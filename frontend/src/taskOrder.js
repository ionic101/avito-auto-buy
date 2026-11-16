export function sortTasks(tasks) {
  return [...tasks].sort((a, b) => Number(!!a.archived) - Number(!!b.archived)
    || new Date(a.scheduledAt) - new Date(b.scheduledAt)
    || (a.position || 0) - (b.position || 0)
    || String(a.createdAt).localeCompare(String(b.createdAt)));
}

export function canMoveTask(tasks, id, targetId) {
  const ordered = sortTasks(tasks);
  const from = ordered.findIndex((t) => t.id === id);
  const to = ordered.findIndex((t) => t.id === targetId);
  return from >= 0 && to >= 0 && from !== to
    && ordered.slice(Math.min(from, to), Math.max(from, to) + 1).every((t) =>
      !t.archived && t.status === 'pending'
      && new Date(t.scheduledAt).getTime() === new Date(ordered[from].scheduledAt).getTime());
}

export function holdsQueue(task) {
  return ['passedQueue', 'payment_unconfirmed'].includes(task.queueState);
}

export const QUEUE_LABELS = {
  waiting: 'Ожидает очереди',
  deferred: 'Отложен в конец группы',
  inQueue: 'В очереди',
  inQueueLowPurchaseChance: 'В очереди · шанс мал',
  passedQueue: 'Очередь пройдена · оплачиваем',
  payment_unconfirmed: 'Очередь занята · оплата не подтверждена',
  unknown: 'Повторная проверка очереди',
};
