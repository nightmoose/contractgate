/** Keep contract-search upgrade copy on the current host. */
export function localSearchUpgradeMessage(message: string): string {
  return message.replace(/https:\/\/app\.datacontractgate\.com\/pricing\S*/g, "/pricing");
}