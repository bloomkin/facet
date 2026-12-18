#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// Interleaved XYZ, normal XYZ, linear RGBA. Copy before returning.
typedef void (*ReceiveMesh)(void *, const float *, size_t, const uint32_t *, size_t);
bool facet_load_mesh(const char *path, void *context, ReceiveMesh receive);

typedef void (*ReceivePreview)(void *, const uint8_t *, size_t);
bool facet_solidworks_preview(const char *path, void *context, ReceivePreview receive);
