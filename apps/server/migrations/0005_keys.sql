-- 主鍵の世代。端末を外すたびに新しくする。
alter table fuminel.accounts add column generation bigint not null default 0;

-- 新しい主鍵を受け取る公開の鍵と、主鍵を持つ端末が置いたことを示す印、その鍵に宛てて包んだ主鍵。
--
-- 復元コードは、作ったときに包んだ主鍵（recovery_wrapped）も残す。新しい主鍵がその続きかを、端末が確かめる。
alter table fuminel.accounts
  add column recovery_holder bytea,
  add column recovery_tag bytea,
  add column recovery_given bytea;
alter table fuminel.devices
  add column holder bytea,
  add column tag bytea,
  add column wrapped bytea;
