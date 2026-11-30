/** 业务错误：携带 HTTP 状态码与机器可读 code，前端直接展示 message。 */
export class AppError extends Error {
  constructor(message, { status = 400, code = 'bad_request' } = {}) {
    super(message);
    this.name = 'AppError';
    this.status = status;
    this.code = code;
  }
}

export function badRequest(message, code = 'bad_request') {
  return new AppError(message, { status: 400, code });
}

export function notFound(message = '记录不存在', code = 'not_found') {
  return new AppError(message, { status: 404, code });
}

export function conflict(message, code = 'conflict') {
  return new AppError(message, { status: 409, code });
}
