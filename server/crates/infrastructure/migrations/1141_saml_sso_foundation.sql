-- SPDX-License-Identifier: AGPL-3.0-or-later
-- V1P2-07: Extend organization_unit_member_source ENUM for SAML 2.0 group-to-OU sync.
-- SAML user identity bindings reuse existing public.connected_accounts (provider = 'saml').
ALTER TYPE public.organization_unit_member_source ADD VALUE IF NOT EXISTS 'saml';
