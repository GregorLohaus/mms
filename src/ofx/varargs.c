// The OFX parameter suite's value functions are C-variadic, which stable Rust can call but not define.
// Variadic arguments travel differently from fixed ones on some ABIs (on the stack on Apple arm64,
// position-shared registers on Windows x64), so these shims read them with va_arg and hand plain
// arrays to the Rust implementation in host.rs.

#include <stdarg.h>

typedef int OfxStatus;

enum { KIND_DOUBLE = 0, KIND_INT = 1, KIND_TEXT = 2 };

extern OfxStatus mms_ofx_param_shape(void *param, int *kind, int *count);
extern OfxStatus mms_ofx_param_get(void *param, void **outs);
extern OfxStatus mms_ofx_param_derivative(void *param, void **outs);
extern OfxStatus mms_ofx_param_integral(void *param, double t1, double t2, void **outs);
extern OfxStatus mms_ofx_param_set(void *param, const int *ints, const double *doubles, const char *text);

static OfxStatus read_outs(void *param, va_list *ap, void **outs) {
    int kind = 0, count = 0;
    OfxStatus status = mms_ofx_param_shape(param, &kind, &count);
    if (status != 0) {
        return status;
    }
    for (int i = 0; i < count && i < 4; i++) {
        outs[i] = va_arg(*ap, void *);
    }
    return 0;
}

static OfxStatus store(void *param, va_list *ap) {
    int kind = 0, count = 0;
    OfxStatus status = mms_ofx_param_shape(param, &kind, &count);
    if (status != 0) {
        return status;
    }
    int ints[4] = {0};
    double doubles[4] = {0};
    const char *text = 0;
    for (int i = 0; i < count && i < 4; i++) {
        switch (kind) {
        case KIND_INT: ints[i] = va_arg(*ap, int); break;
        case KIND_TEXT: text = va_arg(*ap, const char *); break;
        default: doubles[i] = va_arg(*ap, double); break;
        }
    }
    return mms_ofx_param_set(param, ints, doubles, text);
}

OfxStatus mms_ofx_param_get_value(void *param, ...) {
    void *outs[4] = {0};
    va_list ap;
    va_start(ap, param);
    OfxStatus status = read_outs(param, &ap, outs);
    va_end(ap);
    return status != 0 ? status : mms_ofx_param_get(param, outs);
}

OfxStatus mms_ofx_param_get_value_at_time(void *param, double time, ...) {
    void *outs[4] = {0};
    va_list ap;
    va_start(ap, time);
    OfxStatus status = read_outs(param, &ap, outs);
    va_end(ap);
    return status != 0 ? status : mms_ofx_param_get(param, outs);
}

OfxStatus mms_ofx_param_get_derivative(void *param, double time, ...) {
    void *outs[4] = {0};
    va_list ap;
    va_start(ap, time);
    OfxStatus status = read_outs(param, &ap, outs);
    va_end(ap);
    return status != 0 ? status : mms_ofx_param_derivative(param, outs);
}

OfxStatus mms_ofx_param_get_integral(void *param, double t1, double t2, ...) {
    void *outs[4] = {0};
    va_list ap;
    va_start(ap, t2);
    OfxStatus status = read_outs(param, &ap, outs);
    va_end(ap);
    return status != 0 ? status : mms_ofx_param_integral(param, t1, t2, outs);
}

OfxStatus mms_ofx_param_set_value(void *param, ...) {
    va_list ap;
    va_start(ap, param);
    OfxStatus status = store(param, &ap);
    va_end(ap);
    return status;
}

OfxStatus mms_ofx_param_set_value_at_time(void *param, double time, ...) {
    va_list ap;
    va_start(ap, time);
    OfxStatus status = store(param, &ap);
    va_end(ap);
    return status;
}
