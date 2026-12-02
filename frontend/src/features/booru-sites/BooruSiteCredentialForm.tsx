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
  testing: boolean;
  tagRefreshAvailable?: boolean;
  /** Present only where the app can open a sign-in window for this site. */
  onSignIn?: () => Promise<void>;
  signingIn?: boolean;
  onSave: (
    payload: ReturnType<typeof toBooruCredentialUpdatePayload>
  ) => Promise<BooruSite>;
  onTest: () => Promise<void>;
  onClearTags: () => void;
  onDelete: () => void;
};

function CookieField({
  className,
  id,
  label,
  clearLabel,
  saved,
  loading,
  help,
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
  error?: string;
  registration: UseFormRegisterReturn;
  onClear: () => void;
}) {
  return (
    <div className={className}>
      <div className="flex items-center gap-2 mb-1">
        <label
          className="form-label text-sm mb-0 text-muted-foreground"
          htmlFor={id}
        >
          {label}
          {saved ? (
            <span className="text-muted-foreground"> · saved</span>
          ) : null}
        </label>
        {saved ? (
          <button
            type="button"
            className="btn btn-link btn-sm p-0 ml-2 align-baseline text-destructive"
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
        {...registration}
      />
      {error ? (
        <div className="text-destructive text-sm mt-1">{error}</div>
      ) : null}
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

/** What the sign-in row says about the saved session, and what its button does. */
export const signInText = (
  site: Pick<BooruSite, 'hasSessionCookie' | 'username' | 'browserSignIn' | 'name'>,
  signingIn: boolean
): { status: string; action: string } => {
  const signedIn = site.username ? `Signed in as ${site.username}` : 'Signed in';
  const status = site.hasSessionCookie ? signedIn : 'Not signed in';
  if (signingIn) return { status, action: 'Waiting for sign-in…' };
  const action = site.hasSessionCookie
    ? 'Sign in again'
    : `Sign in to ${site.browserSignIn ?? site.name}`;
  return { status, action };
};

function SignInRow({
  site,
  signingIn,
  loading,
  onSignIn
}: {
  site: BooruSite;
  signingIn: boolean;
  loading: boolean;
  onSignIn: () => Promise<void>;
}) {
  const { status, action } = signInText(site, signingIn);
  return (
    <div className="col-12 flex flex-wrap items-center gap-3">
      <span className="text-sm" role="status">
        {status}
      </span>
      <button
        type="button"
        className="btn btn-sm btn-outline-light shrink-0 whitespace-nowrap"
        onClick={() => void onSignIn()}
        disabled={signingIn || loading}
        aria-busy={signingIn}
      >
        {action}
      </button>
    </div>
  );
}

function CredentialActions({
  canSave,
  loading,
  testing,
  tagRefreshAvailable,
  onTest,
  onClearTags,
  onDelete
}: {
  /** False where a sign-in window is the only way to set the credentials. */
  canSave: boolean;
  loading: boolean;
  testing: boolean;
  tagRefreshAvailable: boolean;
  onTest: () => Promise<void>;
  onClearTags: () => void;
  onDelete: () => void;
}) {
  return (
    <div className="col-12 flex flex-wrap items-end gap-2">
      {canSave ? (
        <button
          type="submit"
          className="btn btn-sm btn-outline-light shrink-0 whitespace-nowrap"
          disabled={loading}
        >
          Save credentials
        </button>
      ) : null}
      <button
        type="button"
        className="btn btn-sm btn-outline-light shrink-0 whitespace-nowrap"
        onClick={() => void onTest()}
        disabled={testing}
      >
        {testing ? 'Testing…' : 'Test'}
      </button>
      <button
        type="button"
        className="btn btn-sm btn-outline-light shrink-0 whitespace-nowrap"
        onClick={() => onClearTags()}
        disabled={!tagRefreshAvailable}
        title={tagRefreshAvailable ? "Re-read the tags imported from this site" : "Automatic tag refresh is not available in this development build."}
      >
        Re-fetch tags
      </button>
      <button
        type="button"
        className="btn btn-sm btn-outline-danger shrink-0 whitespace-nowrap"
        onClick={() => onDelete()}
      >
        Delete site
      </button>
    </div>
  );
}

export function BooruSiteCredentialForm({
  site,
  schema,
  loading,
  testing,
  tagRefreshAvailable = true,
  onSignIn,
  signingIn = false,
  onSave,
  onTest,
  onClearTags,
  onDelete
}: BooruSiteCredentialFormProps) {
  const fields = useMemo(() => credentialFieldsForSchema(schema), [schema]);
  const formSchema = useMemo(
    () => createBooruCredentialSchema(schema),
    [schema]
  );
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
  } = useForm<
    BooruCredentialFormInput,
    unknown,
    BooruCredentialFormValues
  >({
    resolver: zodResolver(formSchema),
    defaultValues: blankSecrets(site.username)
  });

  useEffect(() => {
    reset(blankSecrets(site.username));
  }, [reset, site.id, site.username]);

  // Blank fields mean "keep" on save, so removing a stored secret needs an
  // explicit null. This is the only path that clears one.
  // A sign-in window replaces the session cookie field, and every FurAffinity field.
  const signInOnly = site.engine === 'furaffinity' && onSignIn !== undefined;
  const keyHelp = site.engine === 'gelbooru' ? GELBOORU_KEY_HELP : null;

  const clearSecret = (field: 'apiKey' | 'sessionCookie') =>
    void onSave({ [field]: null });

  const usernameField = (usernameClass: string) => (
    <div className={usernameClass}>
      <div className="flex items-center gap-2 mb-1">
        <label
          className="form-label text-sm mb-0 text-muted-foreground"
          htmlFor={usernameId}
        >
          {fields.usernameLabel}
        </label>
        {keyHelp ? <HelpPopover text={keyHelp} /> : null}
      </div>
      <input
        id={usernameId}
        type="text"
        className="form-control form-control-sm bg-background text-foreground border-secondary"
        {...register('username')}
      />
    </div>
  );

  return (
    <form
      onSubmit={handleSubmit(async (values) => {
        const updated = await onSave(
          toBooruCredentialUpdatePayload(values, schema)
        );
        reset(blankSecrets(updated.username));
        await onTest();
      })}
      className="row g-2 mt-2 credential-form"
    >
      {onSignIn ? (
        <SignInRow site={site} signingIn={signingIn} loading={loading} onSignIn={onSignIn} />
      ) : site.engine === 'furaffinity' ? (
        <div className="col-12">
          <div className="alert alert-warning py-2 text-sm mb-0" role="alert">
            {FURAFFINITY_WARNING}
          </div>
        </div>
      ) : null}
      {fields.username && site.engine !== 'furaffinity'
        ? usernameField('col-md-4')
        : null}
      {fields.apiKey ? (
        <div className="col-md-4">
          <div className="flex items-center gap-2 mb-1">
            <label
              className="form-label text-sm mb-0 text-muted-foreground"
              htmlFor={apiKeyId}
            >
              {fields.apiKeyLabel}
              {site.hasApiKey ? (
                <span className="text-muted-foreground"> · saved</span>
              ) : null}
            </label>
            {site.hasApiKey ? (
              <button
                type="button"
                className="btn btn-link btn-sm p-0 align-baseline text-destructive"
                aria-label={`Clear the saved ${fields.apiKeyLabel.toLowerCase()}`}
                onClick={() => clearSecret('apiKey')}
                disabled={loading}
              >
                clear
              </button>
            ) : null}
            {keyHelp ? <HelpPopover text={keyHelp} /> : null}
          </div>
          <input
            id={apiKeyId}
            type="password"
            className="form-control form-control-sm bg-background text-foreground border-secondary"
            placeholder={site.hasApiKey ? '••••••••' : ''}
            {...register('apiKey')}
          />
        </div>
      ) : null}
      {signInOnly ? null : site.engine === 'furaffinity' ? (
        <div className="col-12 credential-fields">
          {fields.username ? usernameField('credential-username') : null}
          <CookieField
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
          <CookieField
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
      ) : site.engineSupportsSessionCookie && !onSignIn ? (
        <CookieField
          className="col-md-8"
          id={sessionCookieId}
          label="Session cookie"
          clearLabel="Clear the saved session cookie"
          saved={site.hasSessionCookie}
          loading={loading}
          help={SESSION_COOKIE_HELP}
          registration={register('sessionCookie')}
          onClear={() => clearSecret('sessionCookie')}
        />
      ) : null}
      <CredentialActions
        canSave={!signInOnly}
        loading={loading}
        testing={testing}
        tagRefreshAvailable={tagRefreshAvailable}
        onTest={onTest}
        onClearTags={onClearTags}
        onDelete={onDelete}
      />
    </form>
  );
}
