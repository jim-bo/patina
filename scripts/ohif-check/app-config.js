// OHIF configuration for scripts/ohif-check: one DICOMweb source, the
// proxy in proxy.py, which adds the Patina sign-in token.
window.config = {
  routerBasename: null,
  extensions: [],
  modes: [],
  showStudyList: true,
  maxNumberOfWebWorkers: 3,
  showWarningMessageForCrossOrigin: false,
  showCPUFallbackMessage: false,
  showLoadingIndicator: true,
  strictZSpacingForVolumeViewport: true,
  defaultDataSourceName: 'patina',
  dataSources: [
    {
      namespace: '@ohif/extension-default.dataSourcesModule.dicomweb',
      sourceName: 'patina',
      configuration: {
        friendlyName: 'Patina',
        name: 'patina',
        wadoUriRoot: 'http://127.0.0.1:8099/dicomweb',
        qidoRoot: 'http://127.0.0.1:8099/dicomweb',
        wadoRoot: 'http://127.0.0.1:8099/dicomweb',
        qidoSupportsIncludeField: true,
        imageRendering: 'wadors',
        thumbnailRendering: 'wadors',
        enableStudyLazyLoad: true,
        supportsFuzzyMatching: false,
        supportsWildcard: true,
        staticWado: false,
        dicomUploadEnabled: false,
        bulkDataURI: { enabled: false },
        omitQuotationForMultipartRequest: true,
      },
    },
  ],
};
