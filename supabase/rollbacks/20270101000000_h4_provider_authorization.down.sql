-- ROLLBACK for the provider authorization migration. Drops membership, duty and consent records. Review before use: it erases that history.
drop function if exists h4.provider_visible(text, text);
drop function if exists h4.session_memberships(text, uuid, uuid);
drop function if exists h4.ack_provider_changes(bigint[]);
drop function if exists h4.pending_provider_changes();
drop view if exists h4.provider_state;
drop table if exists bhive.h4_location_consents, bhive.h4_duty_sessions, bhive.h4_providers;
drop table if exists recon.h4_location_consents, recon.h4_duty_sessions, recon.h4_providers;
drop function if exists h4.queue_provider_change();
drop table if exists h4.provider_changes;
revoke usage on schema h4 from h4_authz;
-- The role is cluster-wide and may be used by another database, so it stays.
