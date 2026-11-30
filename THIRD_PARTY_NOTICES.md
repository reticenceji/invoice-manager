# 第三方组件与许可

本项目的便携版包含 Node.js 运行时，并内置了一个 PDF 处理库，用于在本机执行服务端代码。

## Node.js

- 项目主页：https://nodejs.org
- 许可证：MIT License
- 便携版打包时会把 Node.js 发行版中的 `LICENSE` 文件放在 `runtime/LICENSE`。

## pdf-lib

- 版本：1.17.1
- 用途：在服务端合并 PDF、嵌入 JPEG/PNG，生成项目材料汇总 PDF
- 项目主页：https://github.com/Hopding/pdf-lib
- 来源：npm 包 `pdf-lib@1.17.1` 的 `dist/pdf-lib.esm.min.js`，原样保存为 `src/vendor/pdf-lib.mjs`
- 许可证：MIT License，全文见 `src/vendor/pdf-lib.LICENSE`

## 其他

项目前端为原生 HTML/CSS/JavaScript，没有引入其他第三方 npm 依赖；运行和便携版构建都不需要执行 `npm install`。
