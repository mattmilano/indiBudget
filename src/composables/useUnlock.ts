/**
 * What the unlock screen does, kept apart from how it looks so it can be
 * tested without a window.
 *
 * Unlocking opens the budget in Rust. The window is then reloaded rather than
 * having the app mounted into it, so startup runs from the top exactly as it
 * does for a budget without encryption — the user agreement check and all.
 */
import { ref } from 'vue';

export type UnlockPhase = 'idle' | 'working' | 'notice';

export interface UnlockDeps {
  /** Resolves to a sentence to show before carrying on, if there is one. */
  unlock: (password: string) => Promise<string | null>;
  /** Start the app again, now that the budget is open. */
  reload: () => void;
}

/** Tauri rejects with the backend's sentence as a plain string. */
function sentenceOf(e: unknown): string {
  if (typeof e === 'string' && e.trim()) return e;
  if (e instanceof Error && e.message) return e.message;
  return 'indiBudget could not unlock the budget. Try again.';
}

export function useUnlock(deps: UnlockDeps) {
  const password = ref('');
  const phase = ref<UnlockPhase>('idle');
  const error = ref<string | null>(null);
  const notice = ref<string | null>(null);

  async function submit() {
    if (phase.value === 'working') return;
    if (!password.value) {
      error.value = 'Enter your password.';
      return;
    }
    phase.value = 'working';
    error.value = null;
    try {
      const said = await deps.unlock(password.value);
      password.value = '';
      if (said) {
        notice.value = said;
        phase.value = 'notice';
      } else {
        deps.reload();
      }
    } catch (e) {
      // The password is cleared so it is not left sitting in the field.
      password.value = '';
      error.value = sentenceOf(e);
      phase.value = 'idle';
    }
  }

  function carryOn() {
    deps.reload();
  }

  return { password, phase, error, notice, submit, carryOn };
}
