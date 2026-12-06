import { expect, test, type Locator, type Page } from './helpers';

test.use({
  hasTouch: true,
  isMobile: true,
  viewport: { width: 390, height: 844 },
  userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148'
});

type Lock = {
  code: string | null;
  face: boolean;
  faceWorks: boolean;
  stateFails: boolean;
  /** Seconds the iPhone says the app last spent in the background. */
  away: number;
  biometricAsks: number;
  /** Frames that had the lock screen before the last Face ID request. */
  framesLocked: number;
};

/** Stands in for the iPhone app: its IPC answers like `AppLock.swift`. */
const iphone = async (page: Page, start: { code?: string; face?: boolean; faceWorks?: boolean; stateFails?: boolean }) => {
  await page.addInitScript((initial: Lock) => {
    const lock = { ...initial };
    let frames = 0;
    const countFrame = () => {
      frames = document.querySelector('.app-lock') ? frames + 1 : 0;
      requestAnimationFrame(countFrame);
    };
    requestAnimationFrame(countFrame);
    Object.assign(window, {
      isTauri: true,
      gooncaveLock: lock,
      __TAURI_INTERNALS__: {
        transformCallback: () => 0,
        invoke: async (command: string, args: { action?: string; code?: string }) => {
          if (command !== 'app_lock') return null;
          switch (args.action) {
            case 'state':
              if (lock.stateFails) throw new Error('Keychain did not answer');
              return { code: lock.code !== null, face: lock.face, biometry: 'faceID', wait: 0 };
            case 'set':
              lock.code = args.code ?? '';
              return { code: true };
            case 'check':
              return { ok: args.code === lock.code, wait: 0 };
            case 'clear':
              lock.code = null;
              return { code: false };
            case 'faceOn':
            case 'faceOff':
              lock.face = args.action === 'faceOn';
              return { face: lock.face };
            case 'away':
              return { away: lock.away };
            case 'biometric':
              lock.biometricAsks += 1;
              lock.framesLocked = frames;
              return lock.faceWorks ? { ok: true } : { ok: false, fallback: true };
          }
          throw new Error(`Unknown action ${args.action}`);
        }
      }
    });
    if (lock.code !== null || lock.face) localStorage.setItem('gooncave.appLock', '1');
  }, {
    code: start.code ?? null,
    face: start.face ?? false,
    faceWorks: start.faceWorks ?? false,
    stateFails: start.stateFails ?? false,
    away: 0,
    biometricAsks: 0,
    framesLocked: 0
  });
};

/** Taps the code on the keypad, as a finger would. */
const enterCode = async (scope: Locator, code: string) => {
  for (const digit of code) await scope.getByRole('button', { name: digit, exact: true }).click();
};

const lockState = (page: Page) => page.evaluate(() => (window as unknown as { gooncaveLock: Lock }).gooncaveLock);

const goAway = (page: Page, state: 'hidden' | 'visible') =>
  page.evaluate((value) => {
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => value });
    document.dispatchEvent(new Event('visibilitychange'));
  }, state);

/** Another app for `minutes`, then back: the iPhone, not the page's clock, counts the time away. */
const awayFor = async (page: Page, minutes: number) => {
  await goAway(page, 'hidden');
  await page.evaluate((seconds) => {
    (window as unknown as { gooncaveLock: Lock }).gooncaveLock.away = seconds;
  }, minutes * 60);
  await goAway(page, 'visible');
};

test('the lock asks for Face ID at launch, takes only the right code, and locks again after 5 minutes away', async ({ page }) => {
  await iphone(page, { code: '1234', face: true });
  await page.goto('/app/gallery');
  const lock = page.getByRole('dialog', { name: 'GoonCave is locked' });
  await expect(lock).toBeVisible();
  await expect.poll(() => lockState(page).then((lock) => lock.biometricAsks)).toBe(1);
  await expect(page.locator('#root')).toHaveJSProperty('inert', true);

  await enterCode(lock, '9999');
  await lock.getByRole('button', { name: 'Unlock', exact: true }).click();
  await expect(lock.getByRole('alert')).toHaveText('Wrong code.');
  await expect(lock).toBeVisible();

  await enterCode(lock, '1234');
  await lock.getByRole('button', { name: 'Unlock', exact: true }).click();
  await expect(lock).toBeHidden();
  await expect(page.locator('#root')).toHaveJSProperty('inert', false);

  // A quick switch to another app and back asks nothing.
  await awayFor(page, 4);
  await expect(lock).toBeHidden();
  expect((await lockState(page)).biometricAsks).toBe(1);

  await awayFor(page, 5);
  await expect(lock).toBeVisible();
  await expect.poll(() => lockState(page).then((lock) => lock.biometricAsks)).toBe(2);
});

test('setting the clock back does not skip the lock after time away', async ({ page }) => {
  await iphone(page, { code: '1234' });
  await page.goto('/app/gallery');
  const lock = page.getByRole('dialog', { name: 'GoonCave is locked' });
  await enterCode(lock, '1234');
  await lock.getByRole('button', { name: 'Unlock', exact: true }).click();
  await expect(lock).toBeHidden();

  // Away 6 minutes by the iPhone's count, while the page's clock went back an hour.
  await goAway(page, 'hidden');
  await page.evaluate(() => {
    const now = Date.now.bind(Date);
    Date.now = () => now() - 60 * 60_000;
    (window as unknown as { gooncaveLock: Lock }).gooncaveLock.away = 6 * 60;
  });
  await goAway(page, 'visible');
  await expect(lock).toBeVisible();
});

test('a return asks for Face ID only once the lock screen is drawn', async ({ page }) => {
  // The iPhone removes its cover on that request: a page still without its lock would show the app.
  await iphone(page, { face: true, faceWorks: true });
  await page.goto('/app/gallery');
  const lock = page.getByRole('dialog', { name: 'GoonCave is locked' });
  await expect.poll(() => lockState(page).then((state) => state.biometricAsks)).toBe(1);
  await expect(lock).toBeHidden();
  await awayFor(page, 6);
  await expect.poll(() => lockState(page).then((state) => state.biometricAsks)).toBe(2);
  expect((await lockState(page)).framesLocked).toBeGreaterThan(0);
  await expect(lock).toBeHidden();
});

test('a code lock alone never asks for Face ID', async ({ page }) => {
  await iphone(page, { code: '1234', faceWorks: true });
  await page.goto('/app/gallery');
  const lock = page.getByRole('dialog', { name: 'GoonCave is locked' });
  await expect(lock.getByRole('button', { name: '5', exact: true })).toBeVisible();
  await expect(lock.getByRole('button', { name: 'Unlock with Face ID' })).toHaveCount(0);
  await enterCode(lock, '1234');
  await lock.getByRole('button', { name: 'Unlock', exact: true }).click();
  await expect(lock).toBeHidden();
  expect((await lockState(page)).biometricAsks).toBe(0);
});

test('a Face ID lock alone unlocks with Face ID and shows no keypad', async ({ page }) => {
  await iphone(page, { face: true, faceWorks: true });
  await page.goto('/app/gallery');
  const lock = page.getByRole('dialog', { name: 'GoonCave is locked' });
  await expect(lock).toBeHidden();
  expect((await lockState(page)).biometricAsks).toBe(1);
  await page.evaluate(() => {
    (window as unknown as { gooncaveLock: Lock }).gooncaveLock.faceWorks = false;
  });
  await awayFor(page, 6);
  await expect(lock).toBeVisible();
  await expect(lock.getByRole('button', { name: '5', exact: true })).toHaveCount(0);
  await expect(lock.getByRole('button', { name: 'Unlock with Face ID' })).toBeVisible();
});

test('a lock the iPhone cannot read at launch still offers the code and Face ID', async ({ page }) => {
  await iphone(page, { code: '1234', stateFails: true });
  await page.goto('/app/gallery');
  const lock = page.getByRole('dialog', { name: 'GoonCave is locked' });
  await expect(lock.getByRole('button', { name: 'Unlock with Face ID' })).toBeVisible();
  await enterCode(lock, '1234');
  await lock.getByRole('button', { name: 'Unlock', exact: true }).click();
  await expect(lock).toBeHidden();
});

test('a lock the iPhone could not read at launch is read again when the app comes back', async ({ page }) => {
  await iphone(page, { code: '1234', stateFails: true });
  await page.goto('/app/gallery');
  const lock = page.getByRole('dialog', { name: 'GoonCave is locked' });
  await expect(lock.getByRole('button', { name: 'Unlock with Face ID' })).toBeVisible();
  await page.evaluate(() => {
    (window as unknown as { gooncaveLock: Lock }).gooncaveLock.stateFails = false;
  });
  await awayFor(page, 1);
  await expect(lock.getByRole('button', { name: 'Unlock with Face ID' })).toHaveCount(0);
  await expect(lock.getByRole('button', { name: '5', exact: true })).toBeVisible();
});

test('a lock read late does not lock again an app the person just unlocked', async ({ page }) => {
  await iphone(page, { code: '1234', stateFails: true });
  await page.goto('/app/settings/extra');
  const lock = page.getByRole('dialog', { name: 'GoonCave is locked' });
  await enterCode(lock, '1234');
  await lock.getByRole('button', { name: 'Unlock', exact: true }).click();
  await expect(lock).toBeHidden();
  await page.evaluate(() => {
    (window as unknown as { gooncaveLock: Lock }).gooncaveLock.stateFails = false;
  });
  await awayFor(page, 1);
  await expect(page.getByRole('checkbox', { name: 'Code' })).toBeChecked();
  await expect(lock).toBeHidden();
});

test('keys typed on the lock do not reach the code sheet under it', async ({ page }) => {
  await iphone(page, { code: '1234' });
  await page.goto('/app/settings/extra');
  const lock = page.getByRole('dialog', { name: 'GoonCave is locked' });
  await expect(lock).toBeVisible();
  await page.keyboard.type('1234');
  await page.keyboard.press('Enter');
  await expect(lock).toBeHidden();
  await page.getByRole('checkbox', { name: 'Code' }).click();
  const off = page.getByRole('dialog', { name: 'Turn off the code' });
  await expect(off).toBeVisible();
  await off.getByRole('button', { name: 'Cancel' }).focus();

  await awayFor(page, 6);
  await expect(lock).toBeVisible();
  await expect(page.locator('.app-lock').first()).toHaveJSProperty('inert', true);
  await page.keyboard.type('1234');
  await page.keyboard.press('Enter');
  await expect(lock).toBeHidden();
  await expect(off.getByText('0 of 4 to 12 digits entered')).toBeAttached();
  expect((await lockState(page)).code).toBe('1234');
});

test('Extra leaves Face ID off and says why when Face ID fails while turning it on', async ({ page }) => {
  await iphone(page, {});
  await page.goto('/app/settings/extra');
  const face = page.getByRole('checkbox', { name: 'Face ID' });
  // click, not check: check() insists the box ends up ticked, and here it must not.
  await face.click();
  await expect(page.getByRole('alert')).toHaveText('Face ID did not work, so it stays off.');
  await expect(face).not.toBeChecked();
  expect(await lockState(page)).toMatchObject({ face: false, biometricAsks: 1 });
});

test('Extra turns Face ID on alone after Face ID works, and off only after Face ID', async ({ page }) => {
  await iphone(page, { faceWorks: true });
  await page.goto('/app/settings/extra');
  const face = page.getByRole('checkbox', { name: 'Face ID' });
  await face.check();
  await expect(face).toBeChecked();
  expect(await lockState(page)).toMatchObject({ face: true, code: null, biometricAsks: 1 });
  await expect(page.getByRole('checkbox', { name: 'Code' })).not.toBeChecked();

  await face.click();
  await page.getByRole('button', { name: 'Unlock with Face ID' }).click();
  await expect(face).not.toBeChecked();
  expect(await lockState(page)).toMatchObject({ face: false, biometricAsks: 2 });
});

test('Extra turns the code on with a repeated code and off only after the code', async ({ page }) => {
  await iphone(page, {});
  await page.goto('/app/settings/extra');
  const toggle = page.getByRole('checkbox', { name: 'Code' });
  await toggle.click();
  const sheet = page.getByRole('dialog', { name: 'Choose a code' });
  await enterCode(sheet, '5678');
  await sheet.getByRole('button', { name: 'Next' }).click();
  const again = page.getByRole('dialog', { name: 'Enter it again' });
  await enterCode(again, '5679');
  await again.getByRole('button', { name: 'Turn on the code' }).click();
  await expect(page.getByRole('dialog', { name: 'Choose a code' }).getByRole('alert')).toHaveText(
    'The codes did not match. Choose a new one.'
  );
  // A hardware keyboard types on the same keypad.
  await page.keyboard.type('5678');
  await page.keyboard.press('Enter');
  await page.keyboard.type('5678');
  await page.keyboard.press('Enter');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(toggle).toBeChecked();
  expect(await lockState(page)).toMatchObject({ code: '5678', face: false });

  await toggle.click();
  const off = page.getByRole('dialog', { name: 'Turn off the code' });
  await enterCode(off, '1111');
  await off.getByRole('button', { name: 'Turn off the code' }).click();
  await expect(off.getByRole('alert')).toHaveText('Wrong code.');
  await expect.poll(() => lockState(page).then((lock) => lock.code)).toBe('5678');
  await enterCode(off, '5678');
  await off.getByRole('button', { name: 'Turn off the code' }).click();
  await expect(toggle).not.toBeChecked();
  await expect.poll(() => lockState(page).then((lock) => lock.code)).toBeNull();
});

test('Cancel closes the code sheet and changes nothing', async ({ page }) => {
  await iphone(page, {});
  await page.goto('/app/settings/extra');
  await page.getByRole('checkbox', { name: 'Code' }).click();
  await page.getByRole('button', { name: 'Cancel' }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await page.getByRole('checkbox', { name: 'Code' }).click();
  await page.getByRole('button', { name: 'Cancel' }).press('Enter');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(page.getByRole('checkbox', { name: 'Code' })).not.toBeChecked();
  await expect(page.locator('#root')).toHaveJSProperty('inert', false);
});
