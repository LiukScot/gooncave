const bank = document.getElementById('bank');
const toggle = document.querySelector('[aria-controls="bank"]');
const copy = bank.querySelector('button');
const statusMessage = bank.querySelector('[role="status"]');

bank.hidden = true;
toggle.hidden = false;
toggle.addEventListener('click', () => {
  bank.hidden = !bank.hidden;
  toggle.setAttribute('aria-expanded', String(!bank.hidden));
  toggle.querySelector('span').textContent = bank.hidden ? 'Show bank details' : 'Hide bank details';
  statusMessage.textContent = '';
});

copy.hidden = false;
copy.addEventListener('click', async () => {
  const iban = bank.querySelector('code').textContent.replace(/\s/g, '');
  try {
    await navigator.clipboard.writeText(iban);
    statusMessage.textContent = 'IBAN copied.';
  } catch {
    statusMessage.textContent = 'Could not copy the IBAN. Select the number above and copy it manually.';
  }
});
