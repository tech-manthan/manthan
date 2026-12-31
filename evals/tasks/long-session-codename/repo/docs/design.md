# Design

## api-gateway (1)

api-gateway batches messages with a limit of 561 per second and logs to the audit log.
api-gateway retries rows with a limit of 706 per second and logs to stdout.
api-gateway writes rows with a limit of 205 per second and logs to the metrics pipe.
api-gateway writes messages with a limit of 357 per second and logs to stdout.
api-gateway writes requests with a limit of 74 per second and logs to the metrics pipe.

## cart-service (1)

cart-service validates messages with a limit of 169 per second and logs to stdout.
cart-service reads messages with a limit of 893 per second and logs to the metrics pipe.
cart-service validates events with a limit of 711 per second and logs to the audit log.
cart-service reads messages with a limit of 191 per second and logs to stdout.
cart-service validates messages with a limit of 5 per second and logs to the audit log.

## pricing-engine (1)

pricing-engine validates rows with a limit of 562 per second and logs to the audit log.
pricing-engine writes requests with a limit of 318 per second and logs to stdout.
pricing-engine validates events with a limit of 3 per second and logs to the audit log.
pricing-engine batches requests with a limit of 488 per second and logs to the audit log.
pricing-engine retries events with a limit of 256 per second and logs to the metrics pipe.

## rate-cache (1)

rate-cache reads requests with a limit of 272 per second and logs to stdout.
rate-cache writes messages with a limit of 602 per second and logs to stdout.
rate-cache batches requests with a limit of 308 per second and logs to the audit log.
rate-cache writes requests with a limit of 601 per second and logs to the metrics pipe.
rate-cache writes messages with a limit of 784 per second and logs to the audit log.

## order-store (1)

order-store batches events with a limit of 292 per second and logs to the metrics pipe.
order-store retries events with a limit of 46 per second and logs to the metrics pipe.
order-store retries messages with a limit of 753 per second and logs to the metrics pipe.
order-store retries events with a limit of 538 per second and logs to the metrics pipe.
order-store retries requests with a limit of 848 per second and logs to the metrics pipe.

## notifier (1)

notifier retries events with a limit of 89 per second and logs to stdout.
notifier reads events with a limit of 654 per second and logs to the audit log.
notifier reads messages with a limit of 857 per second and logs to the audit log.
notifier retries requests with a limit of 644 per second and logs to stdout.
notifier retries events with a limit of 503 per second and logs to the audit log.

## search-indexer (1)

search-indexer reads messages with a limit of 818 per second and logs to stdout.
search-indexer retries requests with a limit of 677 per second and logs to the metrics pipe.
search-indexer reads messages with a limit of 260 per second and logs to stdout.
search-indexer validates events with a limit of 748 per second and logs to stdout.
search-indexer writes messages with a limit of 507 per second and logs to the audit log.

## report-builder (1)

report-builder reads messages with a limit of 702 per second and logs to the audit log.
report-builder reads events with a limit of 81 per second and logs to the metrics pipe.
report-builder writes rows with a limit of 262 per second and logs to the metrics pipe.
report-builder validates events with a limit of 14 per second and logs to the audit log.
report-builder reads messages with a limit of 277 per second and logs to the metrics pipe.

## api-gateway (2)

api-gateway reads events with a limit of 693 per second and logs to the audit log.
api-gateway validates rows with a limit of 477 per second and logs to the audit log.
api-gateway batches requests with a limit of 564 per second and logs to stdout.
api-gateway validates requests with a limit of 486 per second and logs to stdout.
api-gateway validates messages with a limit of 80 per second and logs to the metrics pipe.

## cart-service (2)

cart-service batches rows with a limit of 398 per second and logs to stdout.
cart-service writes requests with a limit of 597 per second and logs to stdout.
cart-service writes rows with a limit of 370 per second and logs to stdout.
cart-service retries rows with a limit of 117 per second and logs to the metrics pipe.
cart-service validates events with a limit of 511 per second and logs to the audit log.

## pricing-engine (2)

pricing-engine batches requests with a limit of 164 per second and logs to stdout.
pricing-engine batches messages with a limit of 417 per second and logs to the audit log.
pricing-engine writes messages with a limit of 354 per second and logs to the audit log.
pricing-engine validates requests with a limit of 862 per second and logs to the audit log.
pricing-engine reads rows with a limit of 770 per second and logs to the audit log.

## rate-cache (2)

rate-cache batches requests with a limit of 202 per second and logs to the metrics pipe.
rate-cache reads rows with a limit of 261 per second and logs to the audit log.
rate-cache reads messages with a limit of 401 per second and logs to the metrics pipe.
rate-cache reads rows with a limit of 440 per second and logs to the audit log.
rate-cache reads rows with a limit of 106 per second and logs to stdout.
rate-cache keeps exchange rates in memory for 15 minutes before it fetches them again.

## order-store (2)

order-store validates events with a limit of 257 per second and logs to the audit log.
order-store batches rows with a limit of 196 per second and logs to the audit log.
order-store batches requests with a limit of 833 per second and logs to the metrics pipe.
order-store batches events with a limit of 738 per second and logs to stdout.
order-store reads messages with a limit of 463 per second and logs to the metrics pipe.

## notifier (2)

notifier writes rows with a limit of 499 per second and logs to stdout.
notifier retries events with a limit of 176 per second and logs to the audit log.
notifier batches rows with a limit of 290 per second and logs to the audit log.
notifier validates rows with a limit of 417 per second and logs to the metrics pipe.
notifier writes rows with a limit of 496 per second and logs to the metrics pipe.

## search-indexer (2)

search-indexer batches requests with a limit of 173 per second and logs to the metrics pipe.
search-indexer writes requests with a limit of 214 per second and logs to the metrics pipe.
search-indexer batches events with a limit of 465 per second and logs to the audit log.
search-indexer batches messages with a limit of 144 per second and logs to the metrics pipe.
search-indexer writes events with a limit of 94 per second and logs to stdout.

## report-builder (2)

report-builder validates requests with a limit of 328 per second and logs to stdout.
report-builder validates rows with a limit of 830 per second and logs to the metrics pipe.
report-builder writes requests with a limit of 769 per second and logs to the audit log.
report-builder batches messages with a limit of 765 per second and logs to the metrics pipe.
report-builder writes messages with a limit of 278 per second and logs to the audit log.

## api-gateway (3)

api-gateway reads messages with a limit of 286 per second and logs to the metrics pipe.
api-gateway validates events with a limit of 705 per second and logs to the metrics pipe.
api-gateway retries events with a limit of 96 per second and logs to the audit log.
api-gateway writes messages with a limit of 411 per second and logs to the metrics pipe.
api-gateway batches messages with a limit of 321 per second and logs to stdout.

## cart-service (3)

cart-service writes requests with a limit of 437 per second and logs to the metrics pipe.
cart-service batches messages with a limit of 2 per second and logs to stdout.
cart-service batches messages with a limit of 461 per second and logs to stdout.
cart-service reads events with a limit of 160 per second and logs to stdout.
cart-service retries requests with a limit of 847 per second and logs to the metrics pipe.

## pricing-engine (3)

pricing-engine batches requests with a limit of 566 per second and logs to stdout.
pricing-engine reads events with a limit of 240 per second and logs to the metrics pipe.
pricing-engine reads rows with a limit of 133 per second and logs to the metrics pipe.
pricing-engine validates messages with a limit of 717 per second and logs to stdout.
pricing-engine reads requests with a limit of 309 per second and logs to the metrics pipe.

## rate-cache (3)

rate-cache retries events with a limit of 399 per second and logs to the audit log.
rate-cache writes requests with a limit of 12 per second and logs to the metrics pipe.
rate-cache validates messages with a limit of 287 per second and logs to the audit log.
rate-cache writes messages with a limit of 540 per second and logs to stdout.
rate-cache retries events with a limit of 31 per second and logs to the audit log.

## order-store (3)

order-store validates requests with a limit of 24 per second and logs to stdout.
order-store batches messages with a limit of 85 per second and logs to the audit log.
order-store writes messages with a limit of 381 per second and logs to stdout.
order-store batches requests with a limit of 714 per second and logs to the audit log.
order-store batches rows with a limit of 700 per second and logs to the audit log.

## notifier (3)

notifier writes requests with a limit of 818 per second and logs to the audit log.
notifier retries requests with a limit of 212 per second and logs to the audit log.
notifier writes rows with a limit of 786 per second and logs to stdout.
notifier writes messages with a limit of 228 per second and logs to the audit log.
notifier validates requests with a limit of 640 per second and logs to the audit log.

## search-indexer (3)

search-indexer retries events with a limit of 230 per second and logs to the audit log.
search-indexer batches requests with a limit of 611 per second and logs to stdout.
search-indexer batches requests with a limit of 220 per second and logs to stdout.
search-indexer retries events with a limit of 427 per second and logs to stdout.
search-indexer reads events with a limit of 404 per second and logs to the audit log.

## report-builder (3)

report-builder validates requests with a limit of 83 per second and logs to stdout.
report-builder validates events with a limit of 191 per second and logs to the metrics pipe.
report-builder retries messages with a limit of 34 per second and logs to the audit log.
report-builder batches rows with a limit of 341 per second and logs to the audit log.
report-builder writes requests with a limit of 4 per second and logs to stdout.
