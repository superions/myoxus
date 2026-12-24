// SPDX-License-Identifier: AGPL-3.0-or-later
// Minimal same-origin transport script for server-rendered MCP OAuth pages.
// Handles theme preference sync, ALTCHA captcha challenge solving when enabled,
// login form submission, pending submit locking, and error announcements.
// Carries zero OAuth authority logic.
(function () {
  "use strict";

  function applyThemePreference() {
    try {
      const pref = window.localStorage.getItem("myoxus-theme");
      if (pref === "light" || pref === "dark") {
        document.documentElement.setAttribute("data-theme", pref);
      } else {
        document.documentElement.removeAttribute("data-theme");
      }
    } catch {
      // Ignore storage restrictions; @media (prefers-color-scheme) remains active.
    }
  }

  function showError(message) {
    const box = document.querySelector("[data-mcp-oauth-error]");
    if (!box) return;
    box.textContent = message;
    box.hidden = false;
  }

  function clearError() {
    const box = document.querySelector("[data-mcp-oauth-error]");
    if (!box) return;
    box.textContent = "";
    box.hidden = true;
  }

  function setSubmitting(form, busy, labelText) {
    const buttons = form.querySelectorAll("[data-mcp-oauth-submit]");
    for (const btn of buttons) {
      if (busy) {
        if (!btn.dataset.originalLabel)
          btn.dataset.originalLabel = btn.textContent;
        btn.disabled = true;
        if (labelText && btn === form._activeSubmitter) {
          btn.textContent = labelText;
        }
      } else {
        btn.disabled = false;
        if (btn.dataset.originalLabel)
          btn.textContent = btn.dataset.originalLabel;
      }
    }
  }

  async function sha256Hex(input) {
    const data = new TextEncoder().encode(input);
    const digest = await window.crypto.subtle.digest("SHA-256", data);
    const bytes = new Uint8Array(digest);
    let hex = "";
    for (const byte of bytes) {
      hex += byte.toString(16).padStart(2, "0");
    }
    return hex;
  }

  async function solveAltchaIfEnabled() {
    if (document.body.dataset.captchaEnabled !== "true") return null;
    const resp = await window.fetch("/api/auth/challenge", {
      method: "GET",
      credentials: "same-origin",
      headers: { Accept: "application/json" },
    });
    if (!resp.ok) {
      throw new Error(
        document.body.dataset.labelCaptchaFailed || "Captcha unavailable",
      );
    }
    const challenge = await resp.json();
    const maxNumber = Number(
      challenge.maxnumber || challenge.maxNumber || 100000,
    );
    const salt = String(challenge.salt || "");
    const target = String(challenge.challenge || "").toLowerCase();
    for (let n = 0; n <= maxNumber; n += 1) {
      const hash = await sha256Hex(salt + String(n));
      if (hash === target) {
        const payload = JSON.stringify({
          algorithm: challenge.algorithm || "SHA-256",
          challenge: challenge.challenge,
          number: n,
          salt: challenge.salt,
          signature: challenge.signature,
        });
        return window.btoa(payload);
      }
    }
    throw new Error(
      document.body.dataset.labelCaptchaFailed || "Captcha failed",
    );
  }

  async function submitAjaxForm(form, isMagicRequest) {
    clearError();
    const busyLabel =
      document.body.dataset.captchaEnabled === "true"
        ? document.body.dataset.labelCaptchaSolving
        : document.body.dataset.labelSigningIn;
    setSubmitting(form, true, busyLabel);
    try {
      const captchaToken = await solveAltchaIfEnabled();
      const tokenInput = form.querySelector("[data-captcha-token]");
      if (tokenInput && captchaToken) tokenInput.value = captchaToken;

      const body = new URLSearchParams(new FormData(form));
      const headers = {
        Accept: "application/json",
        "Content-Type": "application/x-www-form-urlencoded",
      };
      if (captchaToken) headers["x-captcha-token"] = captchaToken;

      const resp = await window.fetch(form.action, {
        method: "POST",
        credentials: "same-origin",
        headers,
        body: body.toString(),
      });
      let data = null;
      try {
        data = await resp.json();
      } catch {
        data = null;
      }
      if (!resp.ok) {
        const msg =
          (data && (data.error_description || data.message)) ||
          `Sign-in failed (${resp.status})`;
        showError(msg);
        setSubmitting(form, false);
        return;
      }
      if (isMagicRequest) {
        const statusEl = document.querySelector(
          "[data-mcp-oauth-magic-status]",
        );
        if (statusEl) {
          statusEl.textContent =
            document.body.dataset.labelMagicLinkSent || "Code sent.";
          statusEl.hidden = false;
        }
        const emailVal = form.querySelector('input[name="email"]')?.value;
        const verifyEmail = document.getElementById(
          "mcp-oauth-magic-verify-email",
        );
        if (emailVal && verifyEmail && !verifyEmail.value) {
          verifyEmail.value = emailVal;
        }
        setSubmitting(form, false);
        return;
      }
      if (data && data.mfaRequired === true) {
        if (data.enrollmentRequired) {
          showError(
            document.body.dataset.labelMfaEnrollmentRequired ||
              "Multi-factor authentication enrollment is required before signing in.",
          );
          setSubmitting(form, false);
          return;
        }
        const mfaForm = document.querySelector("[data-mcp-oauth-mfa-form]");
        const tokenField = mfaForm?.querySelector("[data-mcp-oauth-mfa-token]");
        if (mfaForm && tokenField && typeof data.challengeToken === "string") {
          tokenField.value = data.challengeToken;
          form.hidden = true;
          mfaForm.hidden = false;
          const codeField = mfaForm.querySelector('input[name="code"]');
          if (codeField) codeField.focus();
          setSubmitting(form, false);
          return;
        }
      }
      if (
        data &&
        typeof data.redirectTo === "string" &&
        data.redirectTo.length > 0
      ) {
        window.location.assign(data.redirectTo);
        return;
      }
      window.location.reload();
    } catch (err) {
      showError(err && err.message ? err.message : "Request failed");
      setSubmitting(form, false);
    }
  }

  document.addEventListener("DOMContentLoaded", function () {
    applyThemePreference();

    const brandLogo = document.querySelector("[data-brand-logo]");
    const brandFallback = document.querySelector("[data-brand-fallback]");
    if (brandLogo && brandFallback) {
      const showFallback = function () {
        brandLogo.hidden = true;
        brandFallback.hidden = false;
      };
      brandLogo.addEventListener("error", showFallback, { once: true });
      if (brandLogo.complete && brandLogo.naturalWidth === 0) {
        showFallback();
      }
    }

    const loginForms = document.querySelectorAll("[data-mcp-oauth-login-form]");
    for (const form of loginForms) {
      form.addEventListener("submit", function (event) {
        event.preventDefault();
        this._activeSubmitter = event.submitter || null;
        submitAjaxForm(this, false);
      });
    }

    const magicForms = document.querySelectorAll(
      "[data-mcp-oauth-magic-request]",
    );
    for (const form of magicForms) {
      form.addEventListener("submit", function (event) {
        event.preventDefault();
        this._activeSubmitter = event.submitter || null;
        submitAjaxForm(this, true);
      });
    }

    const submitForms = document.querySelectorAll(
      "[data-mcp-oauth-submit-form]",
    );
    for (const form of submitForms) {
      form.addEventListener("submit", function (event) {
        this._activeSubmitter = event.submitter || null;
        // Preserve the clicked button's name/value (e.g., decision=allow|deny)
        // before disabling buttons so native form POST submits the exact value.
        const submitter = event.submitter;
        if (submitter && submitter.name) {
          const hidden = document.createElement("input");
          hidden.type = "hidden";
          hidden.name = submitter.name;
          hidden.value = submitter.value;
          this.append(hidden);
        }
        setSubmitting(this, true, document.body.dataset.labelSubmitting);
      });
    }
  });
})();
