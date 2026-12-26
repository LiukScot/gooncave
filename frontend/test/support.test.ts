// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import support from '../../website/support.html?raw';

beforeEach(async () => {
  document.body.innerHTML = new DOMParser().parseFromString(support, 'text/html').body.innerHTML;
  const code = document.querySelector('#bank code')!;
  expect(/^IT\d{2}[A-Z]\d{10}[A-Z0-9]{12}$/.test(code.textContent!.replaceAll(' ', ''))).toBe(true);
  code.textContent = 'IT00 X000 0000 0000 0000 0000 000';
  vi.resetModules();
  await import('../../website/support.js');
});

afterEach(() => {
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

it('reveals the bank details and copies only the displayed IBAN without spacing', async () => {
  const write = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
  const toggle = document.querySelector<HTMLButtonElement>('[aria-controls="bank"]')!;
  const panel = document.getElementById('bank')!;
  expect(panel.hidden).toBe(true);
  toggle.click();
  expect(panel.hidden).toBe(false);
  expect(toggle.getAttribute('aria-expanded')).toBe('true');
  panel.querySelector('button')!.click();
  expect(write).toHaveBeenCalledWith('IT00X0000000000000000000000');
  const message = panel.querySelector('[role=status]')!;
  await vi.waitFor(() => expect(message.textContent).toContain('copied'));
  toggle.click();
  expect(panel.hidden).toBe(true);
  expect(toggle.getAttribute('aria-expanded')).toBe('false');
  expect(message.textContent).toBe('');
});

it('keeps the IBAN visible for manual copying when clipboard access is denied', async () => {
  vi.spyOn(navigator.clipboard, 'writeText').mockRejectedValue(new Error('Denied'));
  document.querySelector<HTMLButtonElement>('[aria-controls="bank"]')!.click();
  document.querySelector<HTMLButtonElement>('#bank button')!.click();
  await vi.waitFor(() => expect(document.querySelector('[role=status]')!.textContent).toContain('manually'));
  expect(document.getElementById('bank')!.hidden).toBe(false);
});
