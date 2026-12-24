-- Permit multiple dead-letter/replay cycles for the same delivery.
-- Delivery attempt history remains in public.delivery_attempts.
alter table public.dead_letters
  drop constraint if exists dead_letters_delivery_id_key;
