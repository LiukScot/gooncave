import { zodResolver } from '@hookform/resolvers/zod';
import { useEffect, useState, type FocusEvent } from 'react';
import { useForm, type UseFormRegister, type UseFormRegisterReturn } from 'react-hook-form';

import {
  type BooruSiteAddFormInput,
  type BooruSiteAddFormValues,
  booruSiteAddSchema,
  toBooruSiteCreatePayload
} from './formSchemas';
import {
  ENGINE_LABELS,
  FURAFFINITY_COOKIE_HELP,
  FURAFFINITY_WARNING,
  SESSION_COOKIE_HELP,
  credentialFieldsForSchema
} from './shared';
import { siteEngine, useEngineDetection, type SitePrefill } from './useEngineDetection';

import type {
  BooruCredentialSchema,
  BooruDetectionResult,
  BooruEngineType
} from '@/api';
import { HelpPopover } from '@/components/HelpPopover';
import { ensureHttps } from '@/urlUtils';

type AddBooruSiteFormProps = {
  /** FurAffinity signs in from the site's card instead of asking for cookies here. */
  signInAvailable?: boolean;
  onCreate: (
    payload: ReturnType<typeof toBooruSiteCreatePayload>
  ) => Promise<void>;
  onDetect: (baseUrl: string) => Promise<BooruDetectionResult>;
  prefill?: SitePrefill | null;
};

function DetectionFailure({
  failure
}: {
  failure: Extract<BooruDetectionResult, { error: unknown }>;
}) {
  return (
    <div className="col-12">
      <div className="alert alert-warning py-2 text-sm mb-2">
        {failure.error === 'unreachable'
          ? `Site unreachable. ${failure.message}`
          : 'Could not identify the engine for this site. It may run an unsupported booru engine, require login, or sit behind a CAPTCHA/anti-bot wall. Only recognized engines can be added.'}
      </div>
      {failure.attempts?.length ? (
        <details className="mb-2">
          <summary className="text-muted-foreground text-sm">
            Probe attempts ({failure.attempts.length})
          </summary>
          <table className="table table-sm table-dark table-borderless mt-2 mb-0 text-sm">
            <thead>
              <tr className="text-muted-foreground">
                <th scope="col">Engine</th>
                <th scope="col">Status</th>
                <th scope="col">HTTP</th>
                <th scope="col">Detail</th>
              </tr>
            </thead>
            <tbody>
              {failure.attempts.map((attempt) => (
                <tr key={attempt.engine}>
                  <td>{ENGINE_LABELS[attempt.engine]}</td>
                  <td>
                    <span
                      className={
                        attempt.status === 'matched'
                          ? 'text-success'
                          : attempt.status === 'no-match'
                            ? 'text-muted-foreground'
                            : 'text-warning'
                      }
                    >
                      {attempt.status}
                    </span>
                  </td>
                  <td>{attempt.httpStatus ?? '—'}</td>
                  <td className="text-muted-foreground">
                    {attempt.error ?? ''}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </details>
      ) : null}
    </div>
  );
}

function CredentialFields({
  engine,
  schema,
  supportsSessionCookie,
  register
}: {
  engine: BooruEngineType;
  schema: BooruCredentialSchema;
  supportsSessionCookie: boolean;
  register: UseFormRegister<BooruSiteAddFormInput>;
}) {
  const detectedFields = credentialFieldsForSchema(schema);
  const sessionCookieHelp =
    engine === 'furaffinity'
      ? FURAFFINITY_COOKIE_HELP
      : SESSION_COOKIE_HELP;
  const addUsernameId = 'booru-detected-username';
  const addApiKeyId = 'booru-detected-api-key';
  const addSessionCookieId = 'booru-detected-session-cookie';
  const addCookieAId = 'booru-furaffinity-cookie-a';
  const addCookieBId = 'booru-furaffinity-cookie-b';
  return (
    <>
      {engine === 'furaffinity' ? (
        <div className="col-12">
          <div className="alert alert-warning py-2 text-sm mb-0" role="alert">
            {FURAFFINITY_WARNING}
          </div>
        </div>
      ) : null}
      {detectedFields.username ? (
        <div className="col-md-6">
          <label
            className="form-label text-sm mb-1"
            htmlFor={addUsernameId}
          >
            {detectedFields.usernameLabel}
          </label>
          <input
            id={addUsernameId}
            type="text"
            className="form-control form-control-sm bg-background text-foreground border-secondary"
            {...register('username')}
          />
        </div>
      ) : null}
      {detectedFields.apiKey ? (
        <div className="col-md-6">
          <label className="form-label text-sm mb-1" htmlFor={addApiKeyId}>
            {detectedFields.apiKeyLabel}
          </label>
          <input
            id={addApiKeyId}
            type="password"
            className="form-control form-control-sm bg-background text-foreground border-secondary"
            {...register('apiKey')}
          />
        </div>
      ) : null}
      {engine === 'furaffinity' ? (
        <>
          <div className="col-md-6">
            <div className="flex items-center gap-2 mb-1">
              <label
                className="form-label text-sm mb-0"
                htmlFor={addCookieAId}
              >
                Cookie a
              </label>
              <HelpPopover text={sessionCookieHelp} />
            </div>
            <input
              id={addCookieAId}
              type="password"
              autoComplete="off"
              className="form-control form-control-sm bg-background text-foreground border-secondary"
              {...register('cookieA')}
            />
          </div>
          <div className="col-md-6">
            <label
              className="form-label text-sm mb-1"
              htmlFor={addCookieBId}
            >
              Cookie b
            </label>
            <input
              id={addCookieBId}
              type="password"
              autoComplete="off"
              className="form-control form-control-sm bg-background text-foreground border-secondary"
              {...register('cookieB')}
            />
          </div>
        </>
      ) : supportsSessionCookie ? (
        <div className="col-md-6">
          <div className="flex items-center gap-2 mb-1">
            <label
              className="form-label text-sm mb-0"
              htmlFor={addSessionCookieId}
            >
              Session cookie
            </label>
            <HelpPopover text={sessionCookieHelp} />
          </div>
          <input
            id={addSessionCookieId}
            type="password"
            autoComplete="off"
            className="form-control form-control-sm bg-background text-foreground border-secondary"
            {...register('sessionCookie')}
          />
        </div>
      ) : null}
    </>
  );
}

/**
 * Why the form cannot be sent yet, or null when it can. FurAffinity asks for both
 * cookies here only where no sign-in window can take them.
 */
export const submitProblem = (
  engine: BooruEngineType | null,
  signInAvailable: boolean,
  values: Pick<BooruSiteAddFormValues, 'cookieA' | 'cookieB'>
): string | null => {
  if (!engine) return 'No engine selected. Wait for detection or choose manually.';
  const cookiesMissing = !values.cookieA.trim() || !values.cookieB.trim();
  if (engine === 'furaffinity' && !signInAvailable && cookiesMissing) {
    return 'Cookie a and Cookie b are both required.';
  }
  return null;
};

function DetectionStatus({
  detecting,
  detection
}: {
  detecting: boolean;
  detection: BooruDetectionResult | null;
}) {
  return (
    <>
      {detecting ? (
        <div className="col-12 text-muted-foreground text-sm">
          Detecting engine…
        </div>
      ) : null}
      {detection && 'engine' in detection ? (
        <div className="col-12">
          <div className="flex items-center gap-2 flex-wrap">
            <span className="badge text-bg-success">
              Detected: {ENGINE_LABELS[detection.engine]}
            </span>
          </div>
        </div>
      ) : null}
      {detection && 'error' in detection ? (
        <DetectionFailure failure={detection} />
      ) : null}
    </>
  );
}

/** A half-width labelled text field of the add form, with its validation message under it. */
function SiteTextField({
  id,
  label,
  placeholder,
  registration,
  error,
  onBlur
}: {
  id: string;
  label: string;
  placeholder: string;
  registration: UseFormRegisterReturn;
  error?: string;
  /** Replaces the registration's own blur, as the URL field normalizes what was typed. */
  onBlur?: (value: string) => void;
}) {
  return (
    <div className="col-md-6">
      <label htmlFor={id} className="form-label text-sm mb-1 text-muted-foreground">
        {label}
      </label>
      <input
        id={id}
        type="text"
        className="form-control form-control-sm bg-background text-foreground border-secondary"
        placeholder={placeholder}
        {...registration}
        {...(onBlur ? { onBlur: (event: FocusEvent<HTMLInputElement>) => onBlur(event.target.value) } : {})}
      />
      {error ? <div className="text-destructive text-sm mt-1">{error}</div> : null}
    </div>
  );
}

export function AddBooruSiteForm({
  signInAvailable = false,
  onCreate,
  onDetect,
  prefill
}: AddBooruSiteFormProps) {
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [addingBusy, setAddingBusy] = useState(false);
  const form = useForm<
    BooruSiteAddFormInput,
    unknown,
    BooruSiteAddFormValues
  >({
    resolver: zodResolver(booruSiteAddSchema),
    defaultValues: {
      name: '',
      baseUrl: '',
      username: '',
      apiKey: '',
      sessionCookie: '',
      cookieA: '',
      cookieB: ''
    }
  });
  const {
    register,
    handleSubmit,
    reset,
    setValue,
    watch,
    formState: { errors }
  } = form;
  const baseUrl = watch('baseUrl');
  const normalizedBaseUrl = ensureHttps(baseUrl);
  const { detection, detecting, detectError, clear: clearDetection } = useEngineDetection(
    normalizedBaseUrl,
    onDetect
  );
  const {
    engine: selectedEngine,
    schema: selectedSchema,
    supportsSessionCookie
  } = siteEngine(detection, prefill, normalizedBaseUrl, ensureHttps(prefill?.baseUrl ?? ''));

  useEffect(() => {
    if (!prefill) return;
    setValue('name', prefill.name, { shouldValidate: true });
    setValue('baseUrl', prefill.baseUrl, { shouldValidate: true });
    setSubmitError(null);
    clearDetection();
  }, [clearDetection, prefill, setValue]);

  return (
    <form
      onSubmit={handleSubmit(async (values) => {
        const problem = submitProblem(selectedEngine, signInAvailable, values);
        if (problem || !selectedEngine) {
          setSubmitError(problem);
          return;
        }
        setAddingBusy(true);
        setSubmitError(null);
        try {
          await onCreate(
            toBooruSiteCreatePayload(values, selectedEngine)
          );
          reset();
          clearDetection();
        } catch (error) {
          setSubmitError((error as Error).message);
        } finally {
          setAddingBusy(false);
        }
      })}
      className="row g-2"
    >
      <SiteTextField
        id="booru-name"
        label="Name"
        placeholder="My booru"
        registration={register('name')}
        error={errors.name?.message}
      />
      <SiteTextField
        id="booru-url"
        label="Base URL"
        placeholder="example.com"
        registration={register('baseUrl')}
        error={errors.baseUrl?.message}
        onBlur={(value) => setValue('baseUrl', ensureHttps(value), { shouldValidate: true })}
      />

      <DetectionStatus detecting={detecting} detection={detection} />

      {selectedEngine === 'furaffinity' && signInAvailable ? (
        <p className="col-12 text-muted-foreground text-sm mb-0">
          After adding FurAffinity, sign in from its card below.
        </p>
      ) : selectedEngine ? (
        <CredentialFields
          engine={selectedEngine}
          schema={selectedSchema}
          supportsSessionCookie={supportsSessionCookie}
          register={register}
        />
      ) : null}

      {detectError ? (
        <div className="col-12 text-destructive text-sm">{detectError}</div>
      ) : null}
      {submitError ? (
        <div className="col-12 text-destructive text-sm">{submitError}</div>
      ) : null}

      <div className="col-12 flex gap-2 mt-2">
        <button
          type="submit"
          className="btn btn-sm btn-outline-light"
          disabled={addingBusy || !selectedEngine}
        >
          {addingBusy ? 'Adding…' : 'Add site'}
        </button>
        <button
          type="button"
          className="btn btn-sm btn-outline-light"
          onClick={() => {
            reset();
            clearDetection();
            setSubmitError(null);
          }}
        >
          Reset
        </button>
      </div>
    </form>
  );
}
