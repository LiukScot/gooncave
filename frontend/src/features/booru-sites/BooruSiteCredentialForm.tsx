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
    defaultValues: {
      username: site.username ?? '',
      apiKey: '',
      sessionCookie: '',
      cookieA: '',
      cookieB: ''
    }
  });

  useEffect(() => {
    reset({
      username: site.username ?? '',
      apiKey: '',
      sessionCookie: '',
      cookieA: '',
      cookieB: ''
    });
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
        reset({
          username: updated.username ?? '',
          apiKey: '',
          sessionCookie: '',
          cookieA: '',
          cookieB: ''
        });
        await onTest();
      })}
      className="row g-2 mt-2 credential-form"
    >
      {onSignIn ? (
        <div className="col-12 flex flex-wrap items-center gap-3">
          <span className="text-sm" role="status">
            {site.hasSessionCookie
              ? site.username
                ? `Signed in as ${site.username}`
                : 'Signed in'
              : 'Not signed in'}
          </span>
          <button
            type="button"
            className="btn btn-sm btn-outline-light shrink-0 whitespace-nowrap"
            onClick={() => void onSignIn?.()}
            disabled={signingIn || loading}
            aria-busy={signingIn}
          >
            {signingIn
              ? 'Waiting for sign-in…'
              : site.hasSessionCookie
                ? 'Sign in again'
                : `Sign in to ${site.browserSignIn ?? site.name}`}
          </button>
        </div>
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
      <div className="col-12 flex flex-wrap items-end gap-2">
        {signInOnly ? null : (
          <button
            type="submit"
            className="btn btn-sm btn-outline-light shrink-0 whitespace-nowrap"
            disabled={loading}
          >
            Save credentials
          </button>
        )}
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
    </form>
  );
}
