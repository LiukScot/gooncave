import { zodResolver } from '@hookform/resolvers/zod';
import { useEffect, useMemo } from 'react';
import { useForm, type UseFormRegisterReturn } from 'react-hook-form';

import {
  type BooruCredentialFormInput,
  type BooruCredentialFormValues,
  createBooruCredentialSchema,
  toBooruCredentialUpdatePayload
} from './formSchemas';
import {
  FURAFFINITY_COOKIE_HELP,
  FURAFFINITY_WARNING,
  GELBOORU_KEY_HELP,
  SESSION_COOKIE_HELP,
  credentialFieldsForSchema
} from './shared';

import type { BooruCredentialSchema, BooruSite } from '@/api';
import { HelpPopover } from '@/components/HelpPopover';

type BooruSiteCredentialFormProps = {
  site: BooruSite;
  schema: BooruCredentialSchema;
  loading: boolean;
  /** True where the app can open a sign-in window for this site: it replaces the cookie fields. */
  signInAvailable?: boolean;
  onSave: (payload: ReturnType<typeof toBooruCredentialUpdatePayload>) => Promise<BooruSite>;
  /** Checks the credentials again after a save. */
  onTest: () => Promise<unknown>;
};

/** What each field lets GoonCave do, under the field. */
const HINTS = {
  username: 'Whose favorites GoonCave syncs.',
  userId: 'The number after user_id= on the account options page.',
  apiKey: 'Lets GoonCave search and read your favorites.',
  token: 'Lets GoonCave search as you.',
  sessionCookie: 'Lets GoonCave add and remove favorites.'
};

/** A stored secret: a password field, `· saved` with a clear button once one is stored. */
function SecretField({
  className,
  id,
  label,
  clearLabel,
  saved,
  loading,
  help,
  hint,
  error,
  registration,
  onClear
}: {
  className?: string;
  id: string;
  label: string;
  clearLabel: string;
  saved: boolean;
  loading: boolean;
  help?: string;
  hint?: string;
  error?: string;
  registration: UseFormRegisterReturn;
  onClear: () => void;
}) {
  return (
    <div className={className}>
      <div className="flex items-center gap-2 mb-1">
        <label className="form-label text-sm mb-0 text-muted-foreground" htmlFor={id}>
          {label}
          {saved ? <span className="text-muted-foreground"> · saved</span> : null}
        </label>
        {saved ? (
          <button
            type="button"
            className="btn btn-link btn-sm p-0 align-baseline text-destructive"
            aria-label={clearLabel}
            onClick={onClear}
            disabled={loading}
          >
            clear
          </button>
        ) : null}
        {help ? <HelpPopover text={help} /> : null}
      </div>
      <input
        id={id}
        type="password"
        autoComplete="off"
        className="form-control form-control-sm bg-background text-foreground border-secondary"
        placeholder={saved ? '••••••••' : ''}
        aria-describedby={hint ? `${id}-hint` : undefined}
        {...registration}
      />
      {hint ? (
        <div id={`${id}-hint`} className="text-muted-foreground text-xs mt-1">
          {hint}
        </div>
      ) : null}
      {error ? <div className="text-destructive text-sm mt-1">{error}</div> : null}
    </div>
  );
}

/** The form's values with every secret blank: a blank secret means "keep the saved one". */
const blankSecrets = (username: string | null | undefined): BooruCredentialFormInput => ({
  username: username ?? '',
  apiKey: '',
  sessionCookie: '',
  cookieA: '',
  cookieB: ''
});

export function BooruSiteCredentialForm({
  site,
  schema,
  loading,
  signInAvailable = false,
  onSave,
  onTest
}: BooruSiteCredentialFormProps) {
  const fields = useMemo(() => credentialFieldsForSchema(schema), [schema]);
  const formSchema = useMemo(() => createBooruCredentialSchema(schema), [schema]);
  const usernameId = `site-${site.id}-username`;
  const apiKeyId = `site-${site.id}-api-key`;
  const sessionCookieId = `site-${site.id}-session-cookie`;
  const cookieAId = `site-${site.id}-cookie-a`;
  const cookieBId = `site-${site.id}-cookie-b`;
  const {
    register,
    reset,
    handleSubmit,
    formState: { errors }
  } = useForm<BooruCredentialFormInput, unknown, BooruCredentialFormValues>({
    resolver: zodResolver(formSchema),
    defaultValues: blankSecrets(site.username)
  });

  useEffect(() => {
    reset(blankSecrets(site.username));
  }, [reset, site.id, site.username]);

  // Blank fields mean "keep" on save, so removing a stored secret needs an
  // explicit null. This is the only path that clears one.
  // A sign-in window replaces the session cookie field, and every FurAffinity field.
  const signInOnly = site.engine === 'furaffinity' && signInAvailable;
  const keyHelp = site.engine === 'gelbooru' ? GELBOORU_KEY_HELP : null;

  // onSave shows its own error, so a failed save only stops here.
  const saved = (payload: ReturnType<typeof toBooruCredentialUpdatePayload>) => onSave(payload).catch(() => null);
  const clearSecret = (field: 'apiKey' | 'sessionCookie') => void saved({ [field]: null });

  const usernameField = (usernameClass: string) => (
    <div className={usernameClass}>
      <div className="flex items-center gap-2 mb-1">
        <label className="form-label text-sm mb-0 text-muted-foreground" htmlFor={usernameId}>
          {fields.usernameLabel}
        </label>
        {keyHelp ? <HelpPopover text={keyHelp} /> : null}
      </div>
      <input
        id={usernameId}
        type="text"
        className="form-control form-control-sm bg-background text-foreground border-secondary"
        aria-describedby={`${usernameId}-hint`}
        {...register('username')}
      />
      <div id={`${usernameId}-hint`} className="text-muted-foreground text-xs mt-1">
        {site.engine === 'gelbooru' ? HINTS.userId : HINTS.username}
      </div>
    </div>
  );

  return (
    <form
      onSubmit={handleSubmit(async (values) => {
        const updated = await saved(toBooruCredentialUpdatePayload(values, schema));
        if (!updated) return;
        reset(blankSecrets(updated.username));
        await onTest();
      })}
      className="row g-2 mt-2 credential-form"
    >
      {site.engine === 'furaffinity' && !signInAvailable ? (
        <div className="col-12">
          <div className="alert alert-warning py-2 text-sm mb-0" role="alert">
            {FURAFFINITY_WARNING}
          </div>
        </div>
      ) : null}
      {fields.username && site.engine !== 'furaffinity' ? usernameField('col-12') : null}
      {fields.apiKey ? (
        <SecretField
          className="col-12"
          id={apiKeyId}
          label={fields.apiKeyLabel}
          clearLabel={`Clear the saved ${fields.apiKeyLabel.toLowerCase()}`}
          saved={site.hasApiKey}
          loading={loading}
          help={keyHelp ?? undefined}
          hint={schema === 'token' ? HINTS.token : HINTS.apiKey}
          registration={register('apiKey')}
          onClear={() => clearSecret('apiKey')}
        />
      ) : null}
      {signInOnly ? null : site.engine === 'furaffinity' ? (
        <div className="col-12 credential-fields">
          {fields.username ? usernameField('credential-username') : null}
          <SecretField
            id={cookieAId}
            label="Cookie a"
            clearLabel="Clear the saved cookies a and b"
            saved={site.hasSessionCookie}
            loading={loading}
            help={FURAFFINITY_COOKIE_HELP}
            error={errors.cookieA?.message}
            registration={register('cookieA')}
            onClear={() => clearSecret('sessionCookie')}
          />
          <SecretField
            id={cookieBId}
            label="Cookie b"
            clearLabel="Clear the saved cookies a and b"
            saved={site.hasSessionCookie}
            loading={loading}
            error={errors.cookieB?.message}
            registration={register('cookieB')}
            onClear={() => clearSecret('sessionCookie')}
          />
        </div>
      ) : site.engineSupportsSessionCookie && !signInAvailable ? (
        <SecretField
          className="col-12"
          id={sessionCookieId}
          label="Session cookie"
          clearLabel="Clear the saved session cookie"
          saved={site.hasSessionCookie}
          loading={loading}
          help={SESSION_COOKIE_HELP}
          hint={HINTS.sessionCookie}
          registration={register('sessionCookie')}
          onClear={() => clearSecret('sessionCookie')}
        />
      ) : null}
      {signInOnly ? null : (
        <div className="col-12">
          <button type="submit" className="btn btn-sm btn-outline-light" disabled={loading}>
            Save and check
          </button>
        </div>
      )}
    </form>
  );
}
