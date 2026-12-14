/**
 * The unlock screen, shown instead of the app while an encrypted budget is
 * locked: what it does with a right password, a wrong one, and a budget from
 * before encryption was real.
 */
import { describe, expect, it, vi } from 'vitest';
import { createSSRApp } from 'vue';
import { renderToString } from '@vue/server-renderer';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

const { useUnlock } = await import('../composables/useUnlock');
const { default: UnlockScreen } = await import('../components/UnlockScreen.vue');

function setup(unlock: (password: string) => Promise<string | null>) {
  const reload = vi.fn();
  const state = useUnlock({ unlock: vi.fn(unlock), reload });
  return { ...state, reload };
}

describe('unlocking', () => {
  it('asks for a password before trying', async () => {
    const s = setup(async () => null);
    await s.submit();
    expect(s.error.value).toBe('Enter your password.');
    expect(s.reload).not.toHaveBeenCalled();
  });

  it('starts the app again with the right password', async () => {
    const s = setup(async () => null);
    s.password.value = 'Corr3ctHorse';
    const pending = s.submit();
    expect(s.phase.value).toBe('working');
    await pending;
    expect(s.reload).toHaveBeenCalledOnce();
    expect(s.password.value).toBe('');
  });

  it('shows the sentence for a wrong password, clears the field and lets them try again', async () => {
    const s = setup(async () => {
      throw 'That password is not right. Check it and try again.';
    });
    s.password.value = 'nope';
    await s.submit();
    expect(s.error.value).toBe('That password is not right. Check it and try again.');
    expect(s.phase.value).toBe('idle');
    expect(s.password.value).toBe('');
    expect(s.reload).not.toHaveBeenCalled();
  });

  it('never shows a raw error object', async () => {
    const s = setup(async () => {
      throw { code: 42 };
    });
    s.password.value = 'x';
    await s.submit();
    expect(s.error.value).toBe('indiBudget could not unlock the budget. Try again.');
  });

  it('holds on a notice from the backend until they carry on', async () => {
    const s = setup(async () => 'Your budget file is now encrypted.');
    s.password.value = 'Corr3ctHorse';
    await s.submit();
    expect(s.phase.value).toBe('notice');
    expect(s.notice.value).toBe('Your budget file is now encrypted.');
    expect(s.reload).not.toHaveBeenCalled();
    s.carryOn();
    expect(s.reload).toHaveBeenCalledOnce();
  });
});

describe('the unlock screen', () => {
  const render = (props: Record<string, unknown>) => renderToString(createSSRApp(UnlockScreen, props));

  it('asks for the password, and offers help for a forgotten one', async () => {
    const html = await render({});
    expect(html).toContain('indiBudget is locked');
    expect(html).toContain('type="password"');
    expect(html).toContain('Forgotten your password?');
    expect(html).not.toContain('data-test="upgrade"');
  });

  it('says a budget from an earlier version is about to be encrypted for real', async () => {
    const html = await render({ needsUpgrade: true });
    expect(html).toContain('data-test="upgrade"');
    expect(html).toContain('did not actually encrypt your budget file');
  });
});
