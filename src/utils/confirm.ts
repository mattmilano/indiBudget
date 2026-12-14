/**
 * Ask a yes-or-no question and wait for the answer.
 *
 * In the app, Tauri's dialog plugin replaces `window.confirm` with a version
 * that returns a promise, because the bridge to the native dialog has no way
 * to block. A promise is always truthy, so `if (!confirm(...)) return;` never
 * returned: every "Are you sure?" went ahead whatever the person clicked.
 * Awaiting the answer works with the promise and with a browser's ordinary
 * `confirm` alike, so always ask through this.
 */
export async function askToConfirm(message: string): Promise<boolean> {
  const answer = window.confirm(message) as unknown as boolean | Promise<boolean>;
  return Boolean(await answer);
}
