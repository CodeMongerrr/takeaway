/** A Durable Object has one alarm: it is only ever moved earlier, so nothing waits on a later one. */
export async function alarmBy(storage: DurableObjectStorage, at: number) {
  const set = await storage.getAlarm();
  if (set === null || at < set) await storage.setAlarm(at);
}
