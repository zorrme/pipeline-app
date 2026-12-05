import { useEffect, useState } from 'react';

import type { Deal, DealInput } from '../state/types';

/** Validation mirrors the API edge exactly (§5 422 rules + core constants): company is
 * trimmed to 1..200 chars, contact 1..100, value a whole number of dollars in [0, cap]. */
const COMPANY_MAX_LEN = 200;
const CONTACT_MAX_LEN = 100;
const VALUE_DOLLARS_MAX = 10_000_000_000; // = pipeline_core::VALUE_CENTS_MAX / 100

type FieldName = 'company' | 'contact' | 'value';
type FormErrors = Partial<Record<FieldName, string>>;

interface DealFormProps {
  mode: 'create' | 'edit';
  deal?: Deal; // required for edit; carries the current row to pre-fill
  onSubmit: (input: DealInput) => void;
  onCancel: () => void;
}

export function DealForm({ mode, deal, onSubmit, onCancel }: DealFormProps) {
  const [company, setCompany] = useState(deal ? deal.company : '');
  const [contact, setContact] = useState(deal ? deal.contact : '');
  const [dollars, setDollars] = useState(
    deal ? String(Math.round(deal.valueCents / 100)) : '',
  );
  const [errors, setErrors] = useState<FormErrors>({});

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape') onCancel();
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [onCancel]);

  function validate(): FormErrors | null {
    const next: FormErrors = {};
    const companyValue = company.trim();
    if (!companyValue) next.company = 'Company name is required';
    else if (companyValue.length > COMPANY_MAX_LEN)
      next.company = `Keep it under ${COMPANY_MAX_LEN} characters`;

    const contactValue = contact.trim();
    if (!contactValue) next.contact = 'Contact name is required';
    else if (contactValue.length > CONTACT_MAX_LEN)
      next.contact = `Keep it under ${CONTACT_MAX_LEN} characters`;

    const raw = dollars.trim();
    if (!raw) next.value = 'Deal value is required';
    else {
      const value = Number(raw);
      if (!Number.isInteger(value) || value < 0) next.value = 'Enter a whole number of dollars';
      else if (value > VALUE_DOLLARS_MAX) next.value = 'That deal value is too large';
    }

    return Object.keys(next).length ? next : null;
  }

  function handleSubmit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const validationErrors = validate();
    if (validationErrors) {
      setErrors(validationErrors);
      return;
    }
    onSubmit({
      company: company.trim(),
      contact: contact.trim(),
      valueCents: Math.round(Number(dollars.trim())) * 100,
    });
  }

  const title = mode === 'create' ? 'Add a deal' : `Edit ${deal?.company ?? 'deal'}`;

  return (
    <div className="sheet-backdrop" onClick={onCancel}>
      <form
        className="sheet"
        role="dialog"
        aria-modal="true"
        aria-labelledby="deal-form-title"
        onSubmit={handleSubmit}
        onClick={event => event.stopPropagation()}
      >
        <h2 id="deal-form-title">{title}</h2>

        <label className="field">
          <span>Company</span>
          <input
            name="company"
            autoComplete="organization"
            maxLength={COMPANY_MAX_LEN}
            value={company}
            onChange={event => setCompany(event.target.value)}
            aria-invalid={errors.company ? 'true' : undefined}
          />
          {errors.company && <p className="field-error">{errors.company}</p>}
        </label>

        <label className="field">
          <span>Contact</span>
          <input
            name="contact"
            autoComplete="name"
            maxLength={CONTACT_MAX_LEN}
            value={contact}
            onChange={event => setContact(event.target.value)}
            aria-invalid={errors.contact ? 'true' : undefined}
          />
          {errors.contact && <p className="field-error">{errors.contact}</p>}
        </label>

        <label className="field">
          <span>Deal value (whole dollars)</span>
          <input
            name="value"
            type="number"
            step={1}
            min={0}
            inputMode="numeric"
            value={dollars}
            onChange={event => setDollars(event.target.value)}
            aria-invalid={errors.value ? 'true' : undefined}
          />
          {errors.value && <p className="field-error">{errors.value}</p>}
        </label>

        <div className="sheet-actions">
          <button type="button" className="pill sheet-cancel" onClick={onCancel}>
            Cancel
          </button>
          <button type="submit" className="pill sheet-save">
            {mode === 'create' ? 'Add deal' : 'Save changes'}
          </button>
        </div>
      </form>
    </div>
  );
}
